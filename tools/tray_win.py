"""Windows x64 counter adapter. Read-only queries, no job object or window hook."""

from __future__ import annotations

import ctypes as c
from pathlib import Path
import os
import subprocess
import time

D = c.c_uint32
U = c.c_uint64
H = c.c_void_p
B = c.c_int32


class Entry(c.Structure):
    _fields_ = [("size", D), ("usage", D), ("pid", D), ("heap", c.c_size_t),
                ("module", D), ("threads", D), ("parent", D), ("priority", B),
                ("flags", D), ("exe", c.c_wchar * 260)]


class Memory(c.Structure):
    _fields_ = [("size", D), ("faults", D)] + [
        (name, U) for name in ("peak", "resident", "peak_paged", "paged", "peak_nonpaged", "nonpaged",
                               "pagefile", "peak_pagefile", "commit", "private_ws", "shared")]


def require(ok):
    if not ok:
        raise ValueError("Incomplete Windows process counters")


def family(root, pinned, table):
    """Retain an observed descendant even if its immediate parent exited."""
    require(root in table and table[root][1] == "workspace")
    parent = table[root][0]
    require(parent not in table or table[parent][1] != "workspace")
    live = {root} | set(pinned).intersection(table)
    # A child may first appear in the same snapshot where its already
    # tracked parent vanishes. Verify its lifetime before admitting it.
    retired = set(pinned) - table.keys()
    while True:
        added = {pid for pid, (parent, _) in table.items() if (parent in live or parent in retired)
                 and pid not in live}
        if not added:
            return live
        live.update(added)


class Api:
    def __init__(self):
        require(c.sizeof(H) == 8 and c.sizeof(Entry) == 568 and c.sizeof(Memory) == 96)
        kernel = c.WinDLL("kernel32", use_last_error=True)

        def function(name, result, *args):
            f = getattr(kernel, name)
            f.restype, f.argtypes = result, args
            return f

        self.snapshot = function("CreateToolhelp32Snapshot", H, D, D)
        self.first = function("Process32FirstW", B, H, c.POINTER(Entry))
        self.next = function("Process32NextW", B, H, c.POINTER(Entry))
        self.open = function("OpenProcess", H, D, B, D)
        self.close = function("CloseHandle", B, H)
        self.get_times = function("GetProcessTimes", B, H, *([c.POINTER(U)] * 4))
        self.memory = function("K32GetProcessMemoryInfo", B, H, c.POINTER(Memory), D)
        self.path = function("QueryFullProcessImageNameW", B, H, D, c.c_wchar_p, c.POINTER(D))
        self.awake = function("QueryUnbiasedInterruptTime", B, c.POINTER(U))
        self.wait = function("WaitForSingleObject", D, H, D)
        self.session = function("ProcessIdToSessionId", B, D, c.POINTER(D))

    def table(self):
        h = self.snapshot(2, 0)  # TH32CS_SNAPPROCESS, no heaps or modules
        require(h and h != H(-1).value)
        try:
            entry = Entry()
            entry.size = c.sizeof(entry)
            ok = self.first(h, c.byref(entry))
            table = {}
            while ok:
                role = {"moteshift.exe": "workspace", "msedgewebview2.exe": "web"}.get(entry.exe.lower(), "other")
                table[entry.pid] = entry.parent, role
                ok = self.next(h, c.byref(entry))
            require(c.get_last_error() == 18 and table)  # ERROR_NO_MORE_FILES
            return table
        finally:
            self.close(h)

    def times(self, handle):
        born, end, kernel, user = U(), U(), U(), U()
        require(self.get_times(handle, c.byref(born), c.byref(end), c.byref(kernel), c.byref(user)))
        return born.value, (kernel.value + user.value) * 100, end.value

    def sizes(self, handle):
        mem = Memory()
        mem.size = c.sizeof(mem)
        if not self.memory(handle, c.byref(mem), mem.size):
            # Older systems may only support PROCESS_MEMORY_COUNTERS_EX.
            mem = Memory()
            mem.size = Memory.private_ws.offset
            require(self.memory(handle, c.byref(mem), mem.size))
        require(mem.commit and mem.resident)
        return mem.commit, mem.private_ws if 0 < mem.private_ws <= mem.resident else None

    def image(self, handle):
        buf = c.create_unicode_buffer(8192)
        n = D(len(buf))
        require(self.path(handle, 0, buf, c.byref(n)))
        return Path(buf.value).resolve(strict=True)

    def verify_tray(self, pid, program):
        # Ask only about the verified root, in the current user session.
        # Exact arguments distinguish a tray from --single and orphaned workers.
        powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        check = ("$ErrorActionPreference='Stop';"
                 f"$app=Get-CimInstance Win32_Process -Filter 'ProcessId={int(pid)}' -Property CommandLine;"
                 "if($app.CommandLine -cnotin @((''+$env:MOTE_EXPECTED+' --tray'),"
                 "([string][char]34+$env:MOTE_EXPECTED+[char]34+' --tray'))){exit 1};exit 0")
        result = subprocess.run([powershell, "-NoProfile", "-NoLogo", "-NonInteractive", "-Command", check],
                                env=dict(os.environ, MOTE_EXPECTED=str(program)), timeout=12,
                                stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        require(result.returncode == 0)

    def session_id(self, pid):
        session = D()
        require(self.session(pid, c.byref(session)) and session.value)
        return session.value


class WindowsMeter:
    platform = "windows"

    def __init__(self, pid: int, program: Path):
        self.api = Api()
        self.root, self.program = pid, program
        self.pinned = {}
        self.window = None
        self.spent = self.started = self.exited = 0
        self.desktop = self.api.session_id(os.getpid())

    def __enter__(self):
        self.pin(self.root, "workspace")
        try:
            self.api.verify_tray(self.root, self.program)
            self.verify()
            return self
        except BaseException:
            self.__exit__(None, None, None)
            raise

    def __exit__(self, *_):
        for handle, _ in self.pinned.values():
            self.api.close(handle)
        self.pinned.clear()

    def verify(self):
        handle, birth = self.pinned[self.root]
        require(self.api.wait(handle, 0) == 258 and self.api.image(handle) == self.program)
        require(self.api.times(handle)[0] == birth)

    def pin(self, pid, role):
        require(self.api.session_id(pid) == self.desktop)
        # SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION
        handle = self.api.open(0x101000, False, pid)
        require(handle)
        try:
            birth, _, end = self.api.times(handle)
            require(birth and not end)
            if role == "workspace":
                require(self.api.image(handle) == self.program)
            self.pinned[pid] = handle, birth
            self.started += 1
        except BaseException:
            self.api.close(handle)
            raise

    def read(self):
        table = self.api.table()
        members = family(self.root, self.pinned, table)
        retired = {}
        for pid, (handle, born) in list(self.pinned.items()):
            state = self.api.wait(handle, 0)
            if state == 0:
                require(pid not in members and pid != self.root)
                birth, ticks, stop = self.api.times(handle)
                require(birth == born and stop)
                retired[pid] = birth, stop
                self.spent += ticks
                self.exited += 1
                self.api.close(handle)
                del self.pinned[pid]
            else:
                require(state == 258 and pid in members)
        for pid in members - self.pinned.keys():
            self.pin(pid, table[pid][1])
        cpu = self.spent
        parts = {}
        window = None
        for pid in members:
            h, born = self.pinned[pid]
            parent, role = table[pid]
            if pid == self.root:
                role = "tray"
            elif parent in self.pinned:
                require(self.pinned[parent][1] <= born)
            elif parent in retired:
                require(retired[parent][0] <= born <= retired[parent][1])
            if role == "workspace":
                require(window is None)
                window = pid, born
            commit, private = self.api.sizes(h)
            birth, ticks, end = self.api.times(h)
            require(born == birth and not end)
            cpu += ticks
            part = parts.setdefault(role, {"count": 0, "memory": 0, "private_ws": 0})
            part["count"] += 1
            part["memory"] += commit
            before = part["private_ws"]
            part["private_ws"] = None if before is None or private is None else before + private
        after = self.api.table()
        require(members == family(self.root, set(self.pinned) | set(retired), after))
        require(all(table[pid] == after[pid] for pid in members))
        self.window = window
        awake = U()
        require(self.api.awake(c.byref(awake)))
        return ({"elapsed_ns": time.perf_counter_ns(), "awake_ns": awake.value * 100,
                 "cpu_ns": cpu, "started": self.started, "exited": self.exited, "parts": parts},
                frozenset((pid, entry[1]) for pid, entry in self.pinned.items()))

    def take(self):
        # A partial scan must never feed a retry with contaminated counters.
        # Restart the observation explicitly if the tree changed mid-scan.
        return self.read()
