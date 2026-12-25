"""Worktree and input targeting without a live macOS desktop."""

from pathlib import Path
import sys
import unittest
from unittest.mock import call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import gui_cua as gui


class GuiCuaTests(unittest.TestCase):
    def test_selects_checkout_even_with_installed_app_and_other_build(self):
        target = gui.ROOT / "crates/gui/src-tauri"
        with patch.object(gui.subprocess, "run") as process:
            process.return_value.stdout = f"p1\nn/\np2\nn{target}-other\np3\nn{target}\n"
            self.assertEqual(gui.gui_pid(), 3)
            process.return_value.stdout += f"p4\nn{target}\n"
            with self.assertRaisesRegex(ValueError, "Expected one"):
                gui.gui_pid()
            process.return_value.stdout = "p1\nn/\n"
            with self.assertRaisesRegex(ValueError, "Expected one"):
                gui.gui_pid()

    def invoke(self, *args):
        with patch.object(sys, "argv", ["gui_cua.py", *args]), patch("builtins.print"):
            gui.main()

    @patch.object(gui, "gui_pid", return_value=7)
    @patch.object(gui, "call")
    def test_click_targets_exact_control_in_selected_window(self, driver, _pid):
        driver.side_effect = [
            {}, {"windows": [{"window_id": 1}, {"window_id": 2}]},
            {"elements": [{"label": "Add project"}, {"label": "Add", "element_token": "token"}]},
            {},
        ]
        self.invoke("--window", "2", "click", "Add")
        self.assertEqual(driver.call_args_list, [
            call("start_session"), call("list_windows", pid=7),
            call("get_window_state", pid=7, window_id=2, include_screenshot=False,
                 tree_format="elements", query="Add"),
            call("click", pid=7, window_id=2, element_token="token"),
        ])

    @patch.object(gui, "gui_pid", return_value=7)
    @patch.object(gui, "call")
    def test_rejects_ambiguous_stale_and_foreign_windows(self, driver, _pid):
        for args in [[], ["--window", "3"], ["--window", "4"]]:
            driver.side_effect = [{}, {"windows": [
                {"window_id": 1}, {"window_id": 2}, {"window_id": 3, "pid": 8},
            ]}]
            with self.assertRaisesRegex(SystemExit, "Available IDs"):
                self.invoke(*args, "key", "cmd", "n")

    @patch.object(gui, "gui_pid", return_value=7)
    @patch.object(gui, "call")
    def test_duplicate_labels_do_not_send_input(self, driver, _pid):
        driver.side_effect = [{}, {"windows": [{"window_id": 1}]},
                              {"elements": [{"label": "Add", "element_token": "t"}] * 2}]
        with self.assertRaisesRegex(SystemExit, "found 2"):
            self.invoke("click", "Add")

    @patch.object(gui, "call")
    def test_end_after_gui_exits(self, driver):
        driver.return_value = {"active": False}
        self.invoke("end")
        driver.assert_called_once_with("end_session")
