"""The desktop ships one classic script, not a collection of Node modules."""

import io
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

with patch.object(sys, "path", [str(Path(__file__).resolve().parents[1] / "tools"), *sys.path]):
    import dev
    import ui_syntax as ui


HOST = r'''const SCRIPT: &str = concat!(
    include_str!("../ui/z.js"),
    "\n",
    include_str!("../ui/a.js")
);
fn content_from(template: &str, testing: bool) -> Result<String> {
    let self_test = if testing {
        concat!("\n", include_str!("../ui/selftest.js"))
    } else {
        ""
    };
    Ok([head, CSS, middle, SCRIPT, self_test, tail].concat())
}
'''


class DesktopSyntax(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        desktop = self.root / "apps/desktop"
        self.host = desktop / "src/desktop.rs"
        self.host.parent.mkdir(parents=True)
        self.folder = desktop / "ui"
        self.folder.mkdir()
        self.host.write_text(HOST, encoding="utf-8")
        self.write("z.js", 'throw Error("never executed");\nconst shared = 1;')
        self.write("a.js", 'let other = "普通页面";')
        self.write("selftest.js", "const check = 0;")

    def write(self, name, text):
        (self.folder / name).write_bytes(text.encode("utf-8"))

    def check(self):
        ui.check(self.root, dev.environment())

    def test_neither_application_nor_node_injected_options_are_executed(self):
        with patch.dict("os.environ", NODE_OPTIONS="--require=does-not-exist", NODE_PATH="test"):
            self.check()

    def test_duplicate_across_files_points_into_second_included_file(self):
        self.write("a.js", "// private example\r\n// 中文\u2028const shared = 2;")
        with self.assertRaisesRegex(ValueError, r"normal.*a\.js:3") as error:
            self.check()
        self.assertNotIn("shared", str(error.exception))

    def test_only_the_self_test_suffix_conflicts(self):
        self.write("selftest.js", "\nconst shared = 3;")
        with self.assertRaisesRegex(ValueError, r"selftest.*selftest\.js:2"):
            self.check()

    def test_classic_script_rejects_top_level_return_and_unclosed_normal_script(self):
        self.write("a.js", "return 1;")
        with self.assertRaisesRegex(ValueError, "normal"):
            self.check()
        self.write("a.js", "if (true) {")
        self.write("selftest.js", "}")
        with self.assertRaisesRegex(ValueError, "normal"):
            self.check()

    def test_no_invented_separators_or_sorted_filenames(self):
        self.host.write_text(HOST.replace('    "\\n",\n', ''), encoding="utf-8")
        self.write("z.js", "const value = ")
        self.write("a.js", "1;")
        self.check()
        self.write("z.js", "let abc = 123")
        self.write("a.js", "let def = 0;")
        with self.assertRaisesRegex(ValueError, "normal"):
            self.check()

    def test_joined_files_point_at_the_first_real_line_and_preserve_eof(self):
        self.host.write_text(HOST.replace('    "\\n",\n', ''), encoding="utf-8")
        for separator in ("\n", "\r\n", "\u2028", "\u2029"):
            self.write("z.js", "const value = 1;" + separator)
            self.write("a.js", "const value = 2;")
            with self.assertRaisesRegex(ValueError, r"at a\.js:1$") as error:
                self.check()
            self.assertNotIn("z.js", str(error.exception))
        self.write("a.js", "function f() {\n")
        with self.assertRaisesRegex(ValueError, r"at a\.js:2$"):
            self.check()
        self.write("z.js", "const value = 3; ")
        self.write("a.js", "const value = 4;")
        with self.assertRaisesRegex(ValueError, r"at z\.js:1 or a\.js:1$"):
            self.check()

    def test_unknown_assembly_never_degrades_to_checking_a_subset(self):
        for before, after in (("z.js", "absent.js"), ("z.js", "a.js"), ("z.js", "../outside.js"),
                              ("z.js", "selftest.js"), ("concat!", "other!"),
                              ('"\\n",', '" ",'),
                              ("SCRIPT, self_test", "self_test, SCRIPT"),
                              ("if testing", "if !testing")):
            with self.subTest(before=before, after=after):
                self.host.write_text(HOST.replace(before, after), encoding="utf-8")
                with patch.object(ui.subprocess, "run") as run, self.assertRaises(ValueError):
                    self.check()
                run.assert_not_called()
        self.host.write_text(HOST, encoding="utf-8")
        self.write("not-loaded.js", "0")
        with self.assertRaises(ValueError):
            self.check()

    def test_invalid_utf8_or_a_split_end_tag_stops_before_node(self):
        for part in (b"\xff", b'RiPt >";'):
            self.write("z.js", 'const markup = "</sc')
            self.host.write_text(HOST.replace('    "\\n",\n', ''), encoding="utf-8")
            (self.folder / "a.js").write_bytes(part)
            with patch.object(ui.subprocess, "run") as run, self.assertRaises(ValueError):
                self.check()
            run.assert_not_called()

    def test_fail_closed_on_timeout_or_malformed_or_failed_compiler(self):
        with patch.object(ui.subprocess, "run", side_effect=subprocess.TimeoutExpired("node", 1)), \
                self.assertRaises(ValueError):
            self.check()
        for status, reply in ((0, b""), (0, b"ok\nok"), (0, b"selftest:99999"), (1, b"ok")):
            with self.subTest(reply=reply), patch.object(ui.subprocess, "run",
                    return_value=subprocess.CompletedProcess([], status, reply, b"")), \
                    self.assertRaises(ValueError):
                self.check()

    def test_invalid_script_stops_every_entry_before_any_cargo_command(self):
        for name in ("ui-check", "fast", "test", "check", "pre-push"):
            with self.subTest(task=name), patch.object(sys, "argv", ["dev", name]), \
                    patch.object(dev, "verify"), patch.object(dev.history, "check"), \
                    patch.object(sys, "stderr", io.StringIO()), \
                    patch.object(ui, "check", side_effect=ValueError("fixture")) as check, \
                    patch.object(dev, "run") as command:
                self.assertEqual(dev.main(), 1)
                check.assert_called_once()
                command.assert_not_called()
