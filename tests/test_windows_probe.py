"""Exercise both Windows probe build paths without executing a compiler or a device."""

import ctypes
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from tools import windows_probe as probe


class PreparedToolchainTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory(prefix="probe tools & spaces ")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.vc = self.root / "VC/Tools/MSVC/test"
        self.host = self.vc / "bin/Hostx64/x64"
        self.host.mkdir(parents=True)
        for compiler in ("cl.exe", "link.exe"):
            (self.host / compiler).write_bytes(b"synthetic")
        self.env = {"MOTESHIFT_USE_MSVC_ENV": "1", "VCToolsInstallDir": str(self.vc),
                    "CL": "/WX-", "_CL_": "/WX-", "LINK": "/NOLOGO", "_LINK_": "/NOLOGO",
                    "INCLUDE": "fixture headers", "LIB": "fixture libraries", "PATH": "fallback",
                    "ProgramFiles(x86)": str(self.root), "SystemRoot": str(self.root)}
        self.stack = patch.object(sys, "platform", "win32")
        self.stack.start()
        self.addCleanup(self.stack.stop)

    def test_prepared_tools_do_not_need_the_installer(self):
        with patch.dict(os.environ, self.env, clear=True), patch.object(subprocess, "check_output") as vswhere, \
                patch.object(subprocess, "run") as invoke:
            probe.run("self-test")
        vswhere.assert_not_called()
        compile_step, execute = invoke.call_args_list
        args = compile_step.args[0]
        self.assertEqual(args[0], self.host / "cl.exe")
        self.assertEqual(compile_step.kwargs["cwd"], probe.ROOT)
        self.assertTrue(compile_step.kwargs["check"])
        self.assertFalse(compile_step.kwargs.get("shell", False))
        self.assertEqual(compile_step.kwargs["env"]["PATH"].split(os.pathsep)[0], str(self.host))
        self.assertFalse({"CL", "_CL_", "LINK", "_LINK_"} & compile_step.kwargs["env"].keys())
        for required in ["/W4", "/WX", "/std:c++17", "/utf-8", "/DUNICODE", "/D_UNICODE",
                         "/EHsc", "user32.lib", "gdi32.lib", "hid.lib"]:
            self.assertIn(required, args)
            self.assertIn(required, probe.BUILD)
        self.assertIn(probe.ROOT / "platform/windows/m0/KeyCheck.cpp", args)
        binary, mode = execute.args[0]
        self.assertEqual(mode, "--self-test")
        self.assertIn("/Fe" + str(binary), args)
        self.assertIn("/Fo" + str(binary.with_suffix(".obj")), args)
        self.assertFalse(binary.parent.exists())
        self.assertEqual(execute.kwargs["cwd"], probe.ROOT)
        self.assertTrue(execute.kwargs["check"])

    def test_incomplete_or_relative_selection_stops_before_compiling(self):
        for invalid in [{"VCToolsInstallDir": "relative"}, {"VCToolsInstallDir": ""},
                        {"VCToolsInstallDir": str(self.root)}, {"INCLUDE": " "}, {"LIB": ""},
                        {"MOTESHIFT_USE_MSVC_ENV": "maybe"}]:
            with self.subTest(invalid=invalid), patch.dict(os.environ, {**self.env, **invalid}, clear=True), \
                    patch.object(subprocess, "check_output") as vswhere, patch.object(subprocess, "run") as invoke:
                with self.assertRaises(ValueError):
                    probe.run("self-test")
                vswhere.assert_not_called()
                invoke.assert_not_called()
        (self.host / "link.exe").unlink()
        with patch.dict(os.environ, self.env, clear=True), patch.object(subprocess, "run") as invoke:
            with self.assertRaises(ValueError):
                probe.run("self-test")
            invoke.assert_not_called()

    def test_share_or_device_names_are_rejected_without_accessing_them(self):
        for name in ("//server/share/compiler", r"\\server\share\compiler", r"\\?\X:\compiler", r"\\.\X:\compiler"):
            with self.subTest(name=name), patch.dict(os.environ, {**self.env, "VCToolsInstallDir": name}, clear=True), \
                    patch.object(Path, "is_file") as stat, patch.object(subprocess, "run") as invoke:
                with self.assertRaises(ValueError):
                    probe.run("self-test")
                stat.assert_not_called()
                invoke.assert_not_called()

    def test_non_elevated_desktop_modes_are_not_interchanged(self):
        with patch.dict(os.environ, self.env, clear=True), patch.object(ctypes, "windll", create=True) as win:
            win.shell32.IsUserAnAdmin.return_value = 0
            for mode in ("window", "inventory"):
                with self.subTest(mode=mode), patch.object(subprocess, "run") as invoke:
                    probe.run(mode)
                    compile_step, execute = invoke.call_args_list
                    self.assertEqual(compile_step.args[0][0], self.host / "cl.exe")
                    self.assertEqual(execute.args[0][1:], ["--" + mode])
                    self.assertTrue(execute.kwargs["check"])

    def test_no_probe_runs_after_a_failed_compile(self):
        with patch.dict(os.environ, self.env, clear=True), \
                patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(2, "fixture")) as invoke:
            with self.assertRaises(subprocess.CalledProcessError):
                probe.run("self-test")
            self.assertEqual(invoke.call_count, 1)
            self.assertEqual(invoke.call_args.args[0][0], self.host / "cl.exe")

    def test_ci_and_no_opt_in_still_use_the_installed_toolchain(self):
        vcvars = self.root / "VC/Auxiliary/Build/vcvars64.bat"
        vcvars.parent.mkdir(parents=True)
        vcvars.touch()
        for var in [{"MOTESHIFT_USE_MSVC_ENV": ""}, {"CI": "true"}]:
            with patch.dict(os.environ, {**self.env, **var}, clear=True), \
                    patch.object(subprocess, "check_output", return_value=str(self.root)) as vswhere, \
                    patch.object(subprocess, "run") as invoke:
                probe.run("self-test")
                vswhere.assert_called_once()
                compile_step, execute = invoke.call_args_list
                self.assertEqual(compile_step.args[0][0], self.root / "System32/cmd.exe")
                self.assertEqual(compile_step.kwargs["env"]["MOTE_VCVARS"], str(vcvars))
                self.assertEqual(execute.args[0][1], "--self-test")

    def test_an_explicit_path_does_not_allow_privileged_or_ci_device_access(self):
        for mode in ("window", "inventory"):
            with patch.dict(os.environ, self.env, clear=True), patch.object(ctypes, "windll", create=True) as win, \
                    patch.object(subprocess, "run") as invoke:
                win.shell32.IsUserAnAdmin.return_value = 1
                with self.assertRaisesRegex(ValueError, "non-elevated"):
                    probe.run(mode)
                os.environ["CI"] = "true"
                with self.assertRaisesRegex(ValueError, "CI"):
                    probe.run(mode)
                invoke.assert_not_called()
