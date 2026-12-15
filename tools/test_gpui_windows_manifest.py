import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates" / "gitmanager-ui"


class GpuiWindowsManifestTests(unittest.TestCase):
    def test_manifest_requests_common_controls_v6(self):
        manifest = (CRATE / "windows" / "gitmanager.manifest").read_text(encoding="utf-8")
        self.assertIn('name="Microsoft.Windows.Common-Controls"', manifest)
        self.assertIn('version="6.0.0.0"', manifest)
        self.assertIn('publicKeyToken="6595b64144ccf1df"', manifest)

    def test_build_script_embeds_manifest_only_for_windows_msvc_binary(self):
        build_script = (CRATE / "build.rs").read_text(encoding="utf-8")
        self.assertIn('target_os != "windows" || target_env != "msvc"', build_script)
        self.assertIn("cargo:rustc-link-arg-bin=gitmanager-ui=/MANIFEST:EMBED", build_script)
        self.assertIn("/MANIFESTINPUT:{}", build_script)
        self.assertIn("windows/gitmanager.manifest", build_script)


if __name__ == "__main__":
    unittest.main()
