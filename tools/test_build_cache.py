import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class CargoBuildExecutionTests(unittest.TestCase):
    def test_build_script_does_not_reuse_a_separate_workspace_binary_cache(self):
        source = (ROOT / "build.py").read_text(encoding="utf-8")
        self.assertNotIn("workspace_build_cache_matches", source)
        self.assertNotIn("write_workspace_build_cache", source)
        self.assertNotIn("workspace_build_fingerprint", source)
        self.assertNotIn("WORKSPACE_BUILD_CACHE_SCHEMA", source)

    def test_every_sidecar_build_runs_cargo_and_force_mode_cleans_first(self):
        source = (ROOT / "build.py").read_text(encoding="utf-8")
        builder = source.split("def build_gitm_sidecar(", 1)[1].split(
            '@tracked_work("Rust target components")', 1
        )[0]
        force_branch = builder.split("if force_rebuild:", 1)[1].split("command.append(\"build\")", 1)[0]
        self.assertIn('clean_command.extend(["clean"])', force_branch)
        self.assertIn('command.append("build")', builder)
        self.assertIn("result = run_command(", builder)
        self.assertIn("GITMANAGER_FORCE_RUST_BUILD", builder)

    def test_force_rebuild_is_a_supported_build_cli_option(self):
        source = (ROOT / "build.py").read_text(encoding="utf-8")
        self.assertIn('"--force-rust-build"', source)
        self.assertIn('os.environ["GITMANAGER_FORCE_RUST_BUILD"] = "1"', source)


if __name__ == "__main__":
    unittest.main()
