from __future__ import annotations

import http.client
import json
import importlib.util
import urllib.error
import unittest
import tempfile
from pathlib import Path
from unittest import mock


SCRIPT_PATH = Path(__file__).with_name("nextjs_engine_source.py")
SPEC = importlib.util.spec_from_file_location("gitmanager_engine_source", SCRIPT_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError("Could not load nextjs_engine_source.py for tests.")
engine_source = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(engine_source)


class FakeResponse:
    def __init__(self, *, chunks=(), error=None, url=None, status=200, headers=None):
        self.headers = dict(headers or {})
        self.status = status
        self._chunks = list(chunks)
        self._error = error
        self._url = url or "https://api.github.com/repos/Kastrick8/nextjs-engine/branches/main-3"

    def __enter__(self):
        return self

    def __exit__(self, exc_type, exc, traceback):
        return False

    def geturl(self):
        return self._url

    def read(self, _size):
        if self._chunks:
            return self._chunks.pop(0)
        if self._error is not None:
            error, self._error = self._error, None
            raise error
        return b""


class RequestRetryTests(unittest.TestCase):
    URL = "https://api.github.com/repos/Kastrick8/nextjs-engine/branches/main-3"

    def test_retries_a_truncated_chunked_response_from_the_beginning(self):
        interrupted = FakeResponse(error=http.client.IncompleteRead(b"partial", 92833))
        complete = FakeResponse(chunks=[b'{"commit":{"sha":"abc"}}'])
        with (
            mock.patch.object(engine_source.urllib.request, "urlopen", side_effect=[interrupted, complete]) as open_url,
            mock.patch.object(engine_source.time, "sleep"),
        ):
            payload = engine_source.request_bytes(self.URL, 1024, "application/vnd.github+json")

        self.assertEqual(payload, b'{"commit":{"sha":"abc"}}')
        self.assertEqual(open_url.call_count, 2)

    def test_resumes_interrupted_codeload_archive_from_the_partial_byte_offset(self):
        url = "https://codeload.github.com/Kastrick8/nextjs-engine/tar.gz/" + "a" * 40
        partial = FakeResponse(
            chunks=[b"abc"],
            error=http.client.IncompleteRead(b"def", 3),
            url=url,
            headers={"ETag": '"engine-archive-v1"'},
        )
        remainder = FakeResponse(
            chunks=[b"ghi"],
            url=url,
            status=206,
            headers={
                "Content-Range": "bytes 6-8/9",
                "Content-Length": "3",
                "ETag": '"engine-archive-v1"',
            },
        )
        with (
            mock.patch.object(engine_source.urllib.request, "urlopen", side_effect=[partial, remainder]) as open_url,
            mock.patch.object(engine_source.time, "sleep"),
        ):
            payload = engine_source.request_bytes(url, 1024, "application/vnd.github+json")

        self.assertEqual(payload, b"abcdefghi")
        self.assertEqual(open_url.call_count, 2)
        resume_request = open_url.call_args_list[1].args[0]
        headers = {key.lower(): value for key, value in resume_request.header_items()}
        self.assertEqual(headers.get("range"), "bytes=6-")
        self.assertEqual(headers.get("if-range"), '"engine-archive-v1"')

    def test_restarts_codeload_download_when_server_ignores_range(self):
        url = "https://codeload.github.com/Kastrick8/nextjs-engine/tar.gz/" + "b" * 40
        partial = FakeResponse(
            chunks=[b"old"],
            error=http.client.IncompleteRead(b"-partial", 10),
            url=url,
        )
        complete = FakeResponse(chunks=[b"complete-archive"], url=url, status=200)
        with (
            mock.patch.object(engine_source.urllib.request, "urlopen", side_effect=[partial, complete]) as open_url,
            mock.patch.object(engine_source.time, "sleep"),
        ):
            payload = engine_source.request_bytes(url, 1024, "application/vnd.github+json")

        self.assertEqual(payload, b"complete-archive")
        self.assertEqual(open_url.call_count, 2)
        resume_request = open_url.call_args_list[1].args[0]
        headers = {key.lower(): value for key, value in resume_request.header_items()}
        self.assertEqual(headers.get("range"), "bytes=11-")

    def test_retries_temporary_github_server_errors(self):
        unavailable = urllib.error.HTTPError(self.URL, 503, "Service unavailable", {}, None)
        complete = FakeResponse(chunks=[b"ok"])
        with (
            mock.patch.object(engine_source.urllib.request, "urlopen", side_effect=[unavailable, complete]) as open_url,
            mock.patch.object(engine_source.time, "sleep"),
        ):
            payload = engine_source.request_bytes(self.URL, 10, "application/vnd.github+json")

        self.assertEqual(payload, b"ok")
        self.assertEqual(open_url.call_count, 2)

    def test_stops_after_bounded_retries_for_repeated_truncation(self):
        responses = [
            FakeResponse(error=http.client.IncompleteRead(b"partial", 100))
            for _ in range(engine_source.REQUEST_ATTEMPTS)
        ]
        with (
            mock.patch.object(engine_source.urllib.request, "urlopen", side_effect=responses) as open_url,
            mock.patch.object(engine_source.time, "sleep"),
        ):
            with self.assertRaisesRegex(RuntimeError, "after 3 attempts"):
                engine_source.request_bytes(self.URL, 1024, "application/vnd.github+json")

        self.assertEqual(open_url.call_count, engine_source.REQUEST_ATTEMPTS)

    def test_does_not_retry_a_response_that_exceeds_the_size_limit(self):
        response = FakeResponse(chunks=[b"too large"])
        with mock.patch.object(engine_source.urllib.request, "urlopen", return_value=response) as open_url:
            with self.assertRaisesRegex(RuntimeError, "exceeds the configured download limit"):
                engine_source.request_bytes(self.URL, 2, "application/vnd.github+json")

        self.assertEqual(open_url.call_count, 1)


class EngineSourceCacheTests(unittest.TestCase):
    def _write_verified_source(self, cache_root: Path, *, resolved_at: str = "2099-01-01T00:00:00+00:00"):
        source = cache_root / "source"
        (source / "src" / "engine" / "plugins").mkdir(parents=True)
        (source / "package.json").write_text('{"name":"nextjs-engine"}', encoding="utf-8")
        (source / "src" / "engine" / "index.ts").write_text("export {};", encoding="utf-8")
        (source / "src" / "engine" / "plugins" / "enginePlugin.js").write_text("module.exports = {};", encoding="utf-8")
        (source / ".gitmanager-managed-source").write_text("Generated by GitManager.\n", encoding="utf-8")
        checks = {
            name: {
                "run_id": index + 100,
                "conclusion": "success",
                "updated_at": "2026-11-25T00:00:00Z",
                "url": "https://github.com/Kastrick8/nextjs-engine/actions/runs/" + str(index + 100),
            }
            for index, name in enumerate(engine_source.REQUIRED_CHECKS)
        }
        metadata = {
            "repository": "https://github.com/" + engine_source.ENGINE_REPOSITORY,
            "branch": engine_source.ENGINE_BRANCH,
            "branch_head": "b" * 40,
            "commit": "a" * 40,
            "resolved_at": resolved_at,
            "required_checks": checks,
        }
        (source / ".gitmanager-source.json").write_text(json.dumps(metadata), encoding="utf-8")
        return source, metadata

    def test_fresh_verified_source_cache_skips_github_actions_resolution(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(cache_root)
            with mock.patch.object(engine_source, "resolve_latest_green_commit", side_effect=AssertionError("network lookup should be skipped")):
                result = engine_source.ensure_engine_source(cache_root)

            self.assertEqual(result[0], source)
            self.assertEqual(result[1], metadata["commit"])
            self.assertEqual(result[2], metadata["branch_head"])
            self.assertEqual(set(result[3]), set(engine_source.REQUIRED_CHECKS))

    def test_legacy_verified_cache_is_migrated_without_a_network_lookup(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(cache_root)
            metadata.pop("resolved_at")
            (source / ".gitmanager-source.json").write_text(json.dumps(metadata), encoding="utf-8")

            with mock.patch.object(engine_source, "resolve_latest_green_commit", side_effect=AssertionError("legacy cache should migrate locally")):
                engine_source.ensure_engine_source(cache_root)

            migrated = json.loads((source / ".gitmanager-source.json").read_text(encoding="utf-8"))
            self.assertIn("resolved_at", migrated)

    def test_stale_verified_source_is_used_when_github_refresh_fails(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(
                cache_root,
                resolved_at="2000-01-01T00:00:00+00:00",
            )
            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "0"}),
                mock.patch.object(engine_source, "resolve_engine_branch_head", side_effect=RuntimeError("GitHub unavailable")) as branch_lookup,
                mock.patch.object(engine_source, "resolve_latest_green_commit", side_effect=AssertionError("Actions scan should not run after branch lookup fails")),
            ):
                result = engine_source.ensure_engine_source(cache_root)

            branch_lookup.assert_called_once()
            self.assertEqual(result[0], source)
            self.assertEqual(result[1], metadata["commit"])
            self.assertEqual(result[2], metadata["branch_head"])

    def test_refresh_failure_backoff_avoids_repeating_the_network_check(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, _metadata = self._write_verified_source(
                cache_root,
                resolved_at="2000-01-01T00:00:00+00:00",
            )
            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "0"}),
                mock.patch.object(engine_source, "resolve_engine_branch_head", side_effect=RuntimeError("GitHub offline")),
            ):
                engine_source.ensure_engine_source(cache_root)

            stamped = json.loads((source / ".gitmanager-source.json").read_text(encoding="utf-8"))
            self.assertIn("refresh_attempted_at", stamped)

            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "900"}),
                mock.patch.object(
                    engine_source,
                    "resolve_engine_branch_head",
                    side_effect=AssertionError("refresh backoff should avoid another request"),
                ),
            ):
                result = engine_source.ensure_engine_source(cache_root)

            self.assertEqual(result[0], source)

    def test_unchanged_ci_green_branch_head_skips_actions_history_scan(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(
                cache_root,
                resolved_at="2000-01-01T00:00:00+00:00",
            )
            metadata["commit"] = metadata["branch_head"]
            (source / ".gitmanager-source.json").write_text(json.dumps(metadata), encoding="utf-8")

            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "0"}),
                mock.patch.object(engine_source, "resolve_engine_branch_head", return_value=metadata["branch_head"]),
                mock.patch.object(engine_source, "resolve_latest_green_commit", side_effect=AssertionError("Actions scan should be skipped")),
            ):
                result = engine_source.ensure_engine_source(cache_root)

            self.assertEqual(result[1], metadata["commit"])
            self.assertEqual(result[2], metadata["branch_head"])

    def test_unchanged_branch_still_scans_when_cached_ci_green_commit_lags_head(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(
                cache_root,
                resolved_at="2000-01-01T00:00:00+00:00",
            )
            checks = engine_source._source_checks_from_metadata(metadata)

            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "0"}),
                mock.patch.object(engine_source, "resolve_engine_branch_head", return_value=metadata["branch_head"]),
                mock.patch.object(
                    engine_source,
                    "resolve_latest_green_commit",
                    return_value=(metadata["commit"], metadata["branch_head"], checks),
                ) as resolver,
            ):
                result = engine_source.ensure_engine_source(cache_root)

            resolver.assert_called_once_with(metadata["branch_head"])
            self.assertEqual(result[0], source)
            self.assertEqual(result[1], metadata["commit"])

    def test_forced_refresh_does_not_silently_fall_back_to_cached_source(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, _metadata = self._write_verified_source(cache_root)
            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_REFRESH": "1"}),
                mock.patch.object(
                    engine_source,
                    "resolve_latest_green_commit",
                    side_effect=RuntimeError("GitHub unavailable"),
                ),
            ):
                with self.assertRaisesRegex(RuntimeError, "GitHub unavailable"):
                    engine_source.ensure_engine_source(cache_root)

            self.assertTrue((source / ".gitmanager-source.json").is_file())

    def test_archive_refresh_failure_uses_previous_verified_source_without_force(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(
                cache_root,
                resolved_at="2000-01-01T00:00:00+00:00",
            )
            fresh_checks = {
                name: {
                    "id": index + 200,
                    "conclusion": "success",
                    "updated_at": "2026-11-25T01:00:00Z",
                    "html_url": "https://github.com/Kastrick8/nextjs-engine/actions/runs/" + str(index + 200),
                }
                for index, name in enumerate(engine_source.REQUIRED_CHECKS)
            }

            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_CACHE_TTL_SECONDS": "0"}),
                mock.patch.object(engine_source, "resolve_engine_branch_head", return_value="d" * 40),
                mock.patch.object(
                    engine_source,
                    "resolve_latest_green_commit",
                    return_value=("c" * 40, "d" * 40, fresh_checks),
                ),
                mock.patch.object(engine_source, "request_bytes", side_effect=RuntimeError("archive download failed")),
            ):
                result = engine_source.ensure_engine_source(cache_root)

            self.assertEqual(result[0], source)
            self.assertEqual(result[1], metadata["commit"])
            self.assertEqual(result[2], metadata["branch_head"])
            self.assertTrue((source / "src" / "engine" / "index.ts").is_file())

    def test_failed_new_archive_download_preserves_the_previous_verified_source(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-cache-") as temporary:
            cache_root = Path(temporary)
            source, metadata = self._write_verified_source(cache_root)
            fresh_checks = {
                name: {
                    "id": index + 200,
                    "conclusion": "success",
                    "updated_at": "2026-11-25T01:00:00Z",
                    "html_url": "https://github.com/Kastrick8/nextjs-engine/actions/runs/" + str(index + 200),
                }
                for index, name in enumerate(engine_source.REQUIRED_CHECKS)
            }
            with (
                mock.patch.dict(engine_source.os.environ, {"GITMANAGER_ENGINE_REFRESH": "1"}),
                mock.patch.object(engine_source, "resolve_latest_green_commit", return_value=("c" * 40, "d" * 40, fresh_checks)),
                mock.patch.object(engine_source, "request_bytes", side_effect=RuntimeError("archive download failed")),
            ):
                with self.assertRaisesRegex(RuntimeError, "archive download failed"):
                    engine_source.ensure_engine_source(cache_root)

            preserved = json.loads((source / ".gitmanager-source.json").read_text(encoding="utf-8"))
            self.assertEqual(preserved["commit"], metadata["commit"])
            self.assertTrue((source / "src" / "engine" / "index.ts").is_file())


class FrontendBuildCacheTests(unittest.TestCase):
    def _write_export(self, workspace: Path):
        (workspace / "out" / "_next" / "static").mkdir(parents=True)
        (workspace / "out" / "index.html").write_text("<html>GitManager</html>", encoding="utf-8")
        (workspace / "out" / "_next" / "static" / "main.js").write_text("window.gitmanager = true;", encoding="utf-8")

    def _write_workspace_marker(self, workspace: Path):
        (workspace / ".gitmanager-generated-workspace").write_text(
            json.dumps({"engine_commit": "a" * 40, "frontend_sha256": "f" * 64}),
            encoding="utf-8",
        )

    def test_valid_export_is_reused_and_modified_export_is_rejected(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-next-export-") as temporary:
            workspace = Path(temporary)
            self._write_workspace_marker(workspace)
            self._write_export(workspace)
            fingerprint = engine_source._frontend_build_fingerprint(
                workspace,
                "a" * 40,
                (22, 1, 0),
                {"NEXT_TELEMETRY_DISABLED": "1"},
            )

            engine_source._save_frontend_build_cache(workspace, fingerprint)
            self.assertTrue(engine_source._frontend_build_cache_valid(workspace, fingerprint))

            (workspace / "out" / "_next" / "static" / "main.js").write_text("corrupt", encoding="utf-8")
            self.assertFalse(engine_source._frontend_build_cache_valid(workspace, fingerprint))

    def test_frontend_cache_fingerprint_changes_with_public_environment(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-next-export-") as temporary:
            workspace = Path(temporary)
            self._write_workspace_marker(workspace)
            first = engine_source._frontend_build_fingerprint(
                workspace,
                "a" * 40,
                (22, 1, 0),
                {"NEXT_PUBLIC_API_URL": "https://one.example"},
            )
            second = engine_source._frontend_build_fingerprint(
                workspace,
                "a" * 40,
                (22, 1, 0),
                {"NEXT_PUBLIC_API_URL": "https://two.example"},
            )
            self.assertNotEqual(first, second)

    def test_build_frontend_skips_dependency_install_and_next_compiler_on_cache_hit(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-next-export-") as temporary:
            root = Path(temporary)
            workspace = root / "workspace"
            workspace.mkdir()
            self._write_workspace_marker(workspace)
            self._write_export(workspace)
            checks = {
                name: {
                    "id": index + 100,
                    "conclusion": "success",
                    "updated_at": "2026-11-25T00:00:00Z",
                    "html_url": "https://github.com/Kastrick8/nextjs-engine/actions/runs/" + str(index + 100),
                }
                for index, name in enumerate(engine_source.REQUIRED_CHECKS)
            }
            environment = dict(engine_source.os.environ)
            environment["NEXT_TELEMETRY_DISABLED"] = "1"
            environment["NEXTJS_ENGINE_SOURCE_COMMIT"] = "a" * 40
            fingerprint = engine_source._frontend_build_fingerprint(
                workspace,
                "a" * 40,
                (22, 1, 0),
                environment,
            )
            engine_source._save_frontend_build_cache(workspace, fingerprint)

            with (
                mock.patch.object(engine_source, "node_version", return_value=(22, 1, 0)),
                mock.patch.object(engine_source, "ensure_engine_source", return_value=(root / "source", "a" * 40, "b" * 40, checks)),
                mock.patch.object(engine_source, "prepare_workspace", return_value=workspace),
                mock.patch.object(engine_source, "install_engine_build_dependencies", side_effect=AssertionError("npm install should be skipped")),
                mock.patch.object(engine_source, "run_command", side_effect=AssertionError("Next.js build should be skipped")),
            ):
                result = engine_source.build_frontend(root, "build")

            self.assertEqual(result, 0)
            self.assertTrue((workspace / "out" / "engine-source.json").is_file())


class EngineDependencyIntegrityTests(unittest.TestCase):
    def test_rejects_invalid_bundled_p_queue_package_json(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-next-metadata-") as temporary:
            workspace = Path(temporary)
            package = workspace / "node_modules" / "next" / "dist" / "compiled" / "p-queue" / "package.json"
            package.parent.mkdir(parents=True)
            package.write_text('{"name": "p-queue",', encoding="utf-8")

            error = engine_source.validate_next_compiled_metadata(workspace)

            self.assertIsNotNone(error)
            self.assertIn("package metadata is invalid", error)
            self.assertIn("p-queue", error)

    def test_accepts_valid_bundled_p_queue_package_json(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-next-metadata-") as temporary:
            workspace = Path(temporary)
            package = workspace / "node_modules" / "next" / "dist" / "compiled" / "p-queue" / "package.json"
            package.parent.mkdir(parents=True)
            package.write_text('{"name": "p-queue", "version": "1.0.0"}', encoding="utf-8")

            self.assertIsNone(engine_source.validate_next_compiled_metadata(workspace))


class EngineWorkspaceOverlayTests(unittest.TestCase):
    def test_uses_gitmanager_error_hooks_without_modifying_engine_source(self):
        with tempfile.TemporaryDirectory(prefix="gitmanager-engine-overlay-") as temporary:
            root = Path(temporary)
            source = root / "cache" / "source"
            frontend = root / "project" / "frontend"
            (source / "src" / "engine" / "plugins").mkdir(parents=True)
            for directory in ("scripts", "tests", "examples", "docs", "app"):
                (source / directory).mkdir(parents=True, exist_ok=True)
            (source / "package.json").write_text('{"name":"nextjs-engine"}', encoding="utf-8")
            (source / "src" / "engine" / "index.ts").write_text("export {};", encoding="utf-8")
            (source / "src" / "engine" / "plugins" / "enginePlugin.js").write_text("module.exports = {};", encoding="utf-8")
            (source / "app" / "page.tsx").write_text("export default function Page(){ return null; }", encoding="utf-8")
            engine_instrumentation = "export function register(){ throw new Error('Engine source sentinel'); }\\n"
            engine_global_error = "export default function EngineSourceGlobalError(){ return null; }\\n"
            (source / "instrumentation.ts").write_text(engine_instrumentation, encoding="utf-8")
            (source / "app" / "global-error.tsx").write_text(engine_global_error, encoding="utf-8")
            (source / ".gitmanager-source.json").write_text(
                json.dumps({"commit": "a" * 40}), encoding="utf-8"
            )

            (frontend / "app").mkdir(parents=True)
            (frontend / "components").mkdir()
            (frontend / "lib").mkdir()
            (frontend / "app" / "page.tsx").write_text("export default function GitManagerPage(){ return null; }", encoding="utf-8")
            (frontend / "app" / "error.tsx").write_text("export default function GitManagerRouteError(){ return null; }", encoding="utf-8")
            (frontend / "app" / "global-error.tsx").write_text("export default function GitManagerGlobalError(){ return null; }", encoding="utf-8")
            (frontend / "components" / "gitmanager-app.tsx").write_text("export {};", encoding="utf-8")
            (frontend / "lib" / "use-gitmanager.ts").write_text("export {};", encoding="utf-8")
            gitmanager_instrumentation = "export function register(): void {}\\n"
            (frontend / "instrumentation.ts").write_text(gitmanager_instrumentation, encoding="utf-8")
            (frontend / "next.config.js").write_text("module.exports = {};", encoding="utf-8")

            workspace = engine_source.prepare_workspace(root / "project", source)

            self.assertEqual((workspace / "instrumentation.ts").read_text(encoding="utf-8"), gitmanager_instrumentation)
            self.assertIn("GitManagerRouteError", (workspace / "app" / "error.tsx").read_text(encoding="utf-8"))
            self.assertIn("GitManagerGlobalError", (workspace / "app" / "global-error.tsx").read_text(encoding="utf-8"))
            self.assertEqual((source / "instrumentation.ts").read_text(encoding="utf-8"), engine_instrumentation)
            self.assertEqual((source / "app" / "global-error.tsx").read_text(encoding="utf-8"), engine_global_error)
            self.assertTrue(json.loads((workspace / ".gitmanager-generated-workspace").read_text(encoding="utf-8"))["gitmanager_runtime_error_handling_overlay"])



if __name__ == "__main__":
    unittest.main()
