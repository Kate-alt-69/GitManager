import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
MAIN_VIEW = ROOT / "crates" / "gitmanager-ui" / "src" / "main_view.rs"


class GpuiPresentationTests(unittest.TestCase):
    def test_sidebar_uses_the_existing_png_brand_mark_without_wordmark(self):
        source = MAIN_VIEW.read_text(encoding="utf-8")
        self.assertIn('include_bytes!("../../../frontend/static/image/git-managar-orange_default-black.png")', source)
        self.assertNotIn('child(div().font_bold().child("GitManager"))', source)

    def test_repository_cards_expose_task_and_worktree_context(self):
        source = MAIN_VIEW.read_text(encoding="utf-8")
        self.assertIn('task.status == "running" || task.status == "queued"', source)
        self.assertIn('"Working tree clean"', source)
        self.assertIn('"changed · "', source)

    def test_initial_repository_loading_has_skeleton_rows(self):
        source = MAIN_VIEW.read_text(encoding="utf-8")
        self.assertIn("} else if store.loading {", source)
        self.assertIn(".h_3().w_32()", source)

    def test_main_window_has_a_top_right_notification_center(self):
        source = MAIN_VIEW.read_text(encoding="utf-8")
        self.assertIn('Button::new("main-notifications")', source)
        self.assertIn("notifications_open", source)
        self.assertIn("this.mark_notification_read", source)
        self.assertIn("this.dismiss_notification", source)

    def test_classic_light_palette_is_applied_to_main_shell(self):
        source = MAIN_VIEW.read_text(encoding="utf-8")
        self.assertIn(".bg(rgb(0xf3f5f8))", source)
        self.assertIn(".bg(rgb(0xeaf0f6))", source)
        self.assertIn(".bg(rgb(0xf5f7fa))", source)


if __name__ == "__main__":
    unittest.main()
