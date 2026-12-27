"""macOS measurement adapter. Only the live, local tray command imports this."""

from __future__ import annotations

import ctypes as c
from pathlib import Path
import os
import subprocess

U64 = c.c_uint64
COALITION = 20  # PROC_PIDCOALITIONINFO, resource ID first
RUSAGE_V2 = 2


def require(ok: bool) -> None:
    if not ok:
        raise ValueError("Cannot attribute a complete Mac resource group")


class MacMeter:
    platform = "mac"

    def __init__(self, pid: int, program: Path):
        self.lib = c.CDLL("/usr/lib/libSystem.B.dylib")
        self.lib.mach_continuous_time.restype = U64
        self.lib.mach_absolute_time.restype = U64
        ratio = (c.c_uint32 * 2)()
        require(self.lib.mach_timebase_info(c.byref(ratio)) == 0 and ratio[1] > 0)
        self.numer, self.denom = ratio
        self.pid = pid
        self.program = program
        self.resource = self.coalition(pid)
        self.start = self.usage(pid)[0]
        self.window = None
        self.verify()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        pass

    def ns(self, ticks):
        return ticks * self.numer // self.denom

    def coalition(self, pid):
        result = (U64 * 5)()
        if self.lib.proc_pidinfo(pid, COALITION, 0, result, c.sizeof(result)) != c.sizeof(result):
            return None
        return result[0]

    def ledger(self):
        # Versioned tail, stable prefix: created, exited, time nonempty,
        # cumulative CPU in mach ticks (including processes that have exited).
        info = (U64 * 512)()
        require(self.lib.coalition_info_resource_usage(U64(self.resource), info, c.sizeof(info)) == 0)
        require(info[0] > info[1])
        return info[0], info[1], self.ns(info[3])

    def usage(self, pid):
        # rusage_info_v2 begins with a 16-byte UUID. No identifiers leave
        # the probe. Keep only start ticks and ri_phys_footprint.
        buf = (U64 * 64)()
        require(self.lib.proc_pid_rusage(pid, RUSAGE_V2, c.byref(buf)) == 0)
        require(buf[10] > 0 and buf[9] > 0)
        return buf[10], buf[9]

    def matches(self, pid):
        buf = c.create_string_buffer(4096)
        return (self.lib.proc_pidpath(pid, buf, len(buf)) > 0
                and Path(os.fsdecode(buf.value)) == self.program)

    def verify(self):
        require(self.matches(self.pid) and self.usage(self.pid)[0] == self.start)
        require(self.resource and self.coalition(self.pid) == self.resource)
        require(self.lib.responsibility_get_pid_responsible_for_pid(self.pid) == self.pid)
        # Only after verifying that the PID identifies this MoteShift.
        # Do not accept a same-image worker or a single-process instance.
        result = subprocess.run(["/bin/ps", "-ww", "-p", str(self.pid), "-o", "uid=,args="],
                                capture_output=True, timeout=4)
        require(result.returncode == 0 and result.stdout.strip().split(None, 1)
                == [str(os.getuid()).encode(), os.fsencode(self.program) + b" --tray"])

    def role(self, pid):
        if pid == self.pid:
            return "tray"
        name = c.create_string_buffer(1024)
        require(self.lib.proc_name(pid, name, len(name)) > 0)
        if name.value == b"MoteShift":
            require(self.matches(pid))
            return "workspace"
        for prefix, label in ((b"com.apple.WebKit.WebContent", "renderer"),
                              (b"com.apple.WebKit.Networking", "network"),
                              (b"com.apple.WebKit.GPU", "gpu"),
                              (b"com.apple.WebKit", "web_other"),
                              (b"com.apple.Safari", "web_support")):
            if name.value.startswith(prefix):
                return label
        return "other"

    def read(self):
        require(self.matches(self.pid) and self.coalition(self.pid) == self.resource)
        started, exited, _ = self.ledger()
        # Only ask for resource IDs outside the group. A missing member
        # cannot yield a smaller successful reading: check the kernel ledger.
        ids = (c.c_int * 32768)()
        count = self.lib.proc_listallpids(ids, c.sizeof(ids))
        require(0 < count < len(ids))
        members = {i for i in ids[:count] if i > 1 and self.coalition(i) == self.resource}
        require(self.pid in members and len(members) == started - exited)
        parts, identities = {}, set()
        window = None
        for pid in members:
            kids = (c.c_int * 4096)()
            n = self.lib.proc_listchildpids(pid, kids, c.sizeof(kids))
            require(0 <= n < len(kids) and set(kids[:n]) <= members)
            name = self.role(pid)
            birth, size = self.usage(pid)
            require(self.coalition(pid) == self.resource)
            identities.add((pid, birth))
            if name == "workspace":
                require(window is None)
                window = pid, birth
            part = parts.setdefault(name, {"count": 0, "memory": 0, "private_ws": None})
            part["count"] += 1
            part["memory"] += size
        final = self.ledger()
        require(final[:2] == (started, exited) and (self.pid, self.start) in identities)
        self.window = window
        return ({"elapsed_ns": self.ns(self.lib.mach_continuous_time()),
                 "awake_ns": self.ns(self.lib.mach_absolute_time()),
                 "started": started, "exited": exited, "cpu_ns": final[2], "parts": parts},
                frozenset(identities))

    def take(self):
        for _ in range(3):
            try:
                return self.read()
            except ValueError:
                # A helper can exit in the middle of a scan. Never reuse
                # part of the previous list or a partial measurement.
                continue
        raise ValueError("Could not obtain a stable process inventory")
