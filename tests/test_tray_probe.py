"""Synthetic process trees and counters. No native APIs, window or device in CI."""
import ctypes as c
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from tools import tray_probe as probe, tray_mac, tray_win


class FakeClock:
    def __init__(self):
        self.now = 0

    def read(self):
        return self.now

    def sleep(self, amount):
        self.now += round(amount * 1_000_000_000)


def point(index, *, opened=False):
    t = index * probe.report.STEP
    roles = {"tray": {"count": 1, "memory": 1024, "private_ws": None}}
    if opened:
        roles["workspace"] = {"count": 1, "memory": 4096, "private_ws": None}
    return ({"elapsed_ns": 999 + t, "awake_ns": 487 + t, "cpu_ns": 700 + index * 5000,
             "started": 17, "exited": 16, "parts": roles}, frozenset({(77, 2479)}))


class ProbeTests(unittest.TestCase):
    def test_observation_removes_every_local_identifier(self):
        clock = FakeClock()
        meter = Mock(platform="mac")
        meter.take.side_effect = map(point, range(25))
        rows = probe.sample(meter, clock=clock.read, wait=clock.sleep)
        self.assertEqual(rows[0]["started"], 0)
        self.assertNotIn("2479", json.dumps(rows))
        self.assertEqual(rows[-1]["elapsed_ns"], 120_000_000_000)
        self.assertEqual(rows[-1]["cpu_ns"], 120_000)
        meter.take.side_effect = [point(0), point(1, opened=True)]
        with self.assertRaises(ValueError):
            probe.sample(meter, clock=clock.read, wait=clock.sleep)

    def test_another_live_workspace_cannot_inherit_a_window_observation(self):
        clock = FakeClock()
        meter = Mock(window=(8, 50))

        def switched():
            for ix in range(25):
                row, _ = point(ix, opened=True)
                if ix >= 5:
                    meter.window = (9, 115)
                    row["started"] += 1
                    row["exited"] += 1
                yield row, frozenset({(7, 10), meter.window})

        meter.take.side_effect = switched()
        with self.assertRaisesRegex(ValueError, "Workspace changed"):
            probe.sample(meter, window=True, clock=clock.read, wait=clock.sleep)

    def test_cycle_needs_the_users_open_and_close(self):
        for states in ([False, False] + [True] * 21 + [False], [False], [True], [True, False]):
            clock = FakeClock()
            source = iter(states)
            meter = Mock()
            meter.take.side_effect = lambda: point(0, opened=next(source, states[-1]))
            if len(states) > 2:
                probe.until_closed(meter, clock=clock.read, wait=clock.sleep)
                self.assertEqual(clock.now, 27_250_000_000)
            else:
                with self.assertRaises(ValueError):
                    probe.until_closed(meter, clock=clock.read, wait=clock.sleep)

    def test_program_identity_and_ci_guard(self):
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp).resolve() / "MoteShift"
            exe.write_bytes(b"synthetic")
            digest = hashlib.sha256(exe.read_bytes()).hexdigest()
            self.assertEqual(probe.verify_program(exe, digest, "darwin"), exe)
            for name, sha, system in [(exe, digest, "win32"), (exe, "0" * 64, "darwin"),
                                      (Path("MoteShift"), digest, "darwin")]:
                self.assertRaises(ValueError, probe.verify_program, name, sha, system)
            with patch.dict(os.environ, {"CI": "1"}):
                self.assertRaises(ValueError, probe.live, 42, exe, digest, "cycle")
            for invalid in (True, 0, 1, -1, 2**31, 2**32 + 1, os.getpid()):
                self.assertRaises(ValueError, probe.live, invalid, exe, digest, "tray")

    def test_mac_ledger_rejects_omitted_helpers_and_process_changes(self):
        meter = tray_mac.MacMeter.__new__(tray_mac.MacMeter)
        meter.pid, meter.resource, meter.start = 7, 200, 33
        meter.matches = lambda p: p == 7
        meter.coalition = lambda p: 200 if p in (7, 9) else 10
        meter.role = lambda p: "tray" if p == 7 else "web_support"
        meter.usage = lambda p: (33 if p == 7 else 39, 5000)
        meter.lib = Mock()
        meter.lib.proc_listchildpids.return_value = 0
        meter.lib.mach_continuous_time.return_value = 3000
        meter.lib.mach_absolute_time.return_value = 2500
        meter.numer, meter.denom = 125, 3

        def list_processes(buf, _):
            buf[0], buf[1], buf[2] = 7, 9, 22
            return 3
        meter.lib.proc_listallpids.side_effect = list_processes
        meter.ledger = Mock(return_value=(9, 7, 1000))
        row, members = meter.read()
        self.assertEqual(row["elapsed_ns"], 125000)
        self.assertEqual(members, {(7, 33), (9, 39)})
        self.assertEqual(set(row["parts"]), {"tray", "web_support"})
        meter.ledger.return_value = (10, 7, 1000)
        self.assertRaises(ValueError, meter.take)
        meter.ledger.side_effect = [(9, 7, 1000), (10, 8, 2000)]
        self.assertRaises(ValueError, meter.read)

    def test_macos_clock_units_and_accounting_use_the_correct_fields(self):
        meter = tray_mac.MacMeter.__new__(tray_mac.MacMeter)
        meter.numer, meter.denom, meter.resource = 125, 3, 9
        meter.lib = Mock()

        def ledger(_, out, size):
            out[0], out[1], out[2], out[3] = 9, 7, 388, 24
            return 0

        def process(_, version, out):
            self.assertEqual(version, 2)
            data = c.cast(out, c.POINTER(tray_mac.U64))
            data[8], data[9], data[10] = 11000, 2000, 42
            return 0

        meter.lib.coalition_info_resource_usage.side_effect = ledger
        meter.lib.proc_pid_rusage.side_effect = process
        self.assertEqual(meter.ledger(), (9, 7, 1000))
        self.assertEqual(meter.usage(5), (42, 2000))

    def test_timed_out_identity_check_does_not_reveal_pid_or_path(self):
        with tempfile.TemporaryDirectory() as temp:
            directory = Path(temp) / "result"
            args = ["tray_probe.py", "--live", "--pid", "123", "--sha256", "0" * 64,
                    "--program", "private-name", "--output", str(directory), "--mode", "tray"]
            error = subprocess.TimeoutExpired(["ps", "123", "private-name"], 4)
            with patch.object(probe, "live", side_effect=error), patch.object(sys, "argv", args), \
                    patch("builtins.print") as output:
                self.assertEqual(probe.main(), 1)
                shown = str(output.call_args.args)
                self.assertNotIn("123", shown)
                self.assertNotIn("private-name", shown)
                self.assertFalse(directory.exists())

    def test_cycle_rejects_a_changed_worker_or_a_new_one_in_the_cooldown(self):
        for replacement in (True, False):
            clock = FakeClock()
            meter = Mock(window=(3, 2))
            n = 0

            def take():
                nonlocal n
                n += 1
                if n > 13 and replacement:
                    meter.window = (3, 4)
                return point(0, opened=n != 24)
            meter.take.side_effect = take
            self.assertRaises(ValueError, probe.until_closed, meter, clock=clock.read, wait=clock.sleep)

    def test_windows_keeps_the_detached_renderer_but_not_another_browser(self):
        table = {7: (1, "workspace"), 8: (7, "workspace"), 9: (8, "web"), 10: (9, "web"),
                 27: (1, "other"), 28: (27, "web")}
        owned = tray_win.family(7, {}, table)
        self.assertEqual(owned, {7, 8, 9, 10})
        self.assertRaises(ValueError, tray_win.family, 8, {}, table)
        del table[8]
        self.assertEqual(tray_win.family(7, {7, 8}, table), {7, 9, 10})
        self.assertEqual(tray_win.family(7, owned, table), {7, 9, 10})
        self.assertRaises(ValueError, tray_win.family, 27, {}, table)
        self.assertRaises(ValueError, tray_win.family, 8, {}, table)

    def test_late_windows_descendant_must_fit_the_retired_parents_lifetime(self):
        for born in (4, 10, 21):
            api = Mock()
            api.session_id.return_value = 1
            api.open.side_effect = lambda flags, inherit, pid: pid
            api.image.return_value = Path("MoteShift.exe")
            api.wait.return_value = 258
            api.table.return_value = {7: (1, "workspace"), 8: (7, "workspace")}
            api.times.side_effect = lambda pid: (pid, 11, 0)
            api.sizes.return_value = (200, 100)
            with patch.object(tray_win, "Api", return_value=api):
                with tray_win.WindowsMeter(7, Path("MoteShift.exe")) as meter:
                    meter.take()
                    api.table.return_value = {7: (1, "workspace"), 9: (8, "web")}
                    api.wait.side_effect = lambda pid, _: 0 if pid == 8 else 258
                    api.times.side_effect = lambda pid: {7: (7, 11, 0), 8: (8, 99, 20), 9: (born, 4, 0)}[pid]
                    if born == 10:
                        row, members = meter.take()
                        self.assertIn((9, 10), members)
                        self.assertEqual(row["cpu_ns"], 114)
                    else:
                        self.assertRaises(ValueError, meter.take)
            self.assertEqual(api.close.call_count, 3)

    def test_windows_retired_process_contributes_cpu_once(self):
        api = Mock()
        api.session_id.return_value = 1
        api.open.side_effect = lambda rights, _, pid: pid if rights == 0x101000 else None
        api.image.return_value = Path("MoteShift.exe")
        api.table.return_value = {7: (1, "workspace"), 9: (7, "web")}
        api.wait.return_value = 258
        api.times.side_effect = lambda h: (h, h * 10, 0)
        api.sizes.return_value = (200, 100)
        api.awake.return_value = True
        with patch.object(tray_win, "Api", return_value=api):
            with tray_win.WindowsMeter(7, Path("MoteShift.exe")) as meter:
                first, _ = meter.read()
                self.assertEqual(first["cpu_ns"], 160)
                self.assertEqual(first["parts"]["web"]["private_ws"], 100)
                api.table.return_value = {7: (1, "workspace")}
                api.wait.side_effect = lambda h, _: 258 if h == 7 else 0
                api.times.side_effect = lambda h: (h, 80, 0) if h == 7 else (h, 105, 20)
                for _ in range(2):
                    result, _ = meter.read()
                    self.assertEqual(result["cpu_ns"], 185)
                    self.assertEqual(result["exited"], 1)
                    self.assertNotIn("web", result["parts"])
                api.times.side_effect = lambda h: (12, 80, 0)
                self.assertRaises(ValueError, meter.verify)
        self.assertEqual(api.close.call_count, 2)

    def test_old_windows_counter_never_uses_total_resident_as_private(self):
        api = tray_win.Api.__new__(tray_win.Api)

        def ex_only(_, info, size):
            if size != 80:
                return False
            value = c.cast(info, c.POINTER(tray_win.Memory)).contents
            value.commit, value.resident = 1234, 7840
            return True

        api.memory = ex_only
        self.assertEqual(api.sizes(17), (1234, None))
