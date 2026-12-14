#!/usr/bin/env python3
"""End-to-end integrity regressions for the public installer entrypoints."""

from __future__ import annotations

import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest


REPO_ROOT = Path(__file__).resolve().parent.parent
TAG = "v9.9.9"


class QuietHandler(http.server.SimpleHTTPRequestHandler):
    def _rewrite_path(self) -> None:
        for prefix in (
            "/proxy/https://github.com/jeikl/JeikCode/releases/",
            "/proxy/https:/github.com/jeikl/JeikCode/releases/",
            "/mirror/releases/",
        ):
            if self.path.startswith(prefix):
                self.path = "/releases/" + self.path[len(prefix) :]
                break

    def do_GET(self) -> None:
        self._rewrite_path()
        super().do_GET()

    def do_HEAD(self) -> None:
        self._rewrite_path()
        super().do_HEAD()

    def log_message(self, *_args: object) -> None:
        pass


class FixtureServer:
    def __init__(self, root: Path):
        def handler(*args, **kwargs):
            return QuietHandler(*args, directory=str(root), **kwargs)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self) -> str:
        self.thread.start()
        host, port = self.server.server_address
        return f"http://{host}:{port}"

    def __exit__(self, *_exc: object) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class InstallerIntegrityTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(prefix="jeikcode-installer-test-")
        self.root = Path(self.temp.name)
        self.server_root = self.root / "server"
        self.prefix = self.root / "prefix"
        self.home = self.root / "home"
        self.server_root.mkdir()
        self.prefix.mkdir()
        self.home.mkdir()

    def tearDown(self) -> None:
        self.temp.cleanup()

    def target(self) -> tuple[str, str, bytes, str]:
        if os.name == "nt":
            return "windows-x64", ".exe", Path(sys.executable).read_bytes(), "AMD64"
        machine = platform.machine().lower()
        if platform.system() == "Linux" and machine in {"x86_64", "amd64"}:
            return "linux-x64", "", b"#!/bin/sh\necho jeikcode-test\n", "x86_64"
        if platform.system() == "Linux" and machine in {"aarch64", "arm64"}:
            return "linux-arm64", "", b"#!/bin/sh\necho jeikcode-test\n", "aarch64"
        self.skipTest("installer regression targets GitHub Linux x64/arm64 and Windows x64 runners")

    def write_fixture(
        self,
        *,
        hash_override: str | None = None,
        size_override: int | None = None,
        version: str = TAG,
        include_target: bool = True,
        compact: bool = False,
        extra_binaries: dict[str, bytes] | None = None,
    ) -> None:
        target, ext, payload, _arch = self.target()
        entries: dict[str, bytes] = {}
        if include_target:
            entries[target] = payload
        entries.update(extra_binaries or {})

        binaries = {}
        for key, body in entries.items():
            key_ext = ".exe" if key.startswith("windows") else ""
            asset = f"jeikcode-{TAG}-{key}{key_ext}"
            asset_path = self.server_root / "releases" / "download" / TAG / asset
            asset_path.parent.mkdir(parents=True, exist_ok=True)
            asset_path.write_bytes(body)
            binaries[key] = {
                "sha256": hash_override if hash_override is not None else sha256(body),
                "size": size_override if size_override is not None else len(body),
            }
        manifest = {"version": version, "released_at": "2026-10-05", "binaries": binaries}
        manifest_text = (
            json.dumps(manifest, separators=(",", ":")) + "\n"
            if compact
            else json.dumps(manifest, indent=2) + "\n"
        )
        (self.server_root / "latest.json").write_text(manifest_text)
        latest_mirror = self.server_root / "releases" / "latest" / "download" / "latest.json"
        latest_mirror.parent.mkdir(parents=True, exist_ok=True)
        latest_mirror.write_text(manifest_text)
        tag_manifest = self.server_root / "releases" / "download" / TAG / "latest.json"
        tag_manifest.parent.mkdir(parents=True, exist_ok=True)
        tag_manifest.write_text(manifest_text)

    def write_desktop_fixture(
        self,
        *,
        version: str = TAG.lstrip("v"),
        hash_overrides: dict[str, str] | None = None,
    ) -> dict[str, str]:
        specs = {
            "windows-x64": (
                f"JeikCode.Desktop_{version}_x64-setup.exe",
                b"MZ-fake-nsis-installer-payload\n",
            ),
            "darwin-arm64-dmg": (
                f"JeikCode.Desktop_{version}_aarch64.dmg",
                b"fake-dmg-arm64-payload\n",
            ),
            "darwin-x64-dmg": (
                f"JeikCode.Desktop_{version}_x64.dmg",
                b"fake-dmg-x64-payload\n",
            ),
            "linux-x64-deb": (
                f"JeikCode.Desktop_{version}_amd64.deb",
                b"!<arch>\ndebian-binary\n",
            ),
            "linux-x64-appimage": (
                f"JeikCode.Desktop_{version}_amd64.AppImage",
                b"\x7fELFfake-appimage\n",
            ),
        }
        overrides = hash_overrides or {}
        installers = {}
        filenames: dict[str, str] = {}
        for key, (filename, body) in specs.items():
            asset_path = self.server_root / "releases" / "download" / TAG / filename
            asset_path.parent.mkdir(parents=True, exist_ok=True)
            asset_path.write_bytes(body)
            installers[key] = {
                "url": f"https://github.com/jeikl/JeikCode/releases/download/{TAG}/{filename}",
                "filename": filename,
                "sha256": overrides.get(key, sha256(body)),
                "size": len(body),
            }
            filenames[key] = filename

        desktop_manifest = {
            "version": version,
            "notes": "See release page for details",
            "pub_date": "2026-10-05T00:00:00Z",
            "platforms": {},
            "installers": installers,
        }
        text = json.dumps(desktop_manifest, indent=2) + "\n"
        (self.server_root / "desktop-updater.json").write_text(text)
        tag_desktop_manifest = (
            self.server_root / "releases" / "download" / TAG / "desktop-updater.json"
        )
        tag_desktop_manifest.parent.mkdir(parents=True, exist_ok=True)
        tag_desktop_manifest.write_text(text)
        return filenames

    def run_installer(
        self,
        base_url: str,
        *,
        manifest: str = "latest.json",
        requested_version: str | None = None,
        architecture: str | None = None,
        uname_s: str | None = None,
        uname_m: str | None = None,
        processor_arch: str | None = None,
        openwrt: str | None = None,
        prompt_answer: str | None = None,
        skip_desktop_exec: bool = False,
        install_mode: str | None = None,
        linux_desktop_format: str | None = None,
        use_default_urls: bool = False,
        extra_env: dict[str, str] | None = None,
    ) -> subprocess.CompletedProcess[str]:
        _target, _ext, _payload, arch = self.target()
        env = os.environ.copy()
        for key in (
            "JEIKCODE_MANIFEST_URL",
            "JEIKCODE_DOWNLOAD_BASE",
            "JEIKCODE_MIRROR",
            "JEIKCODE_INSTALL_MODE",
            "JEIKCODE_INSTALL_DESKTOP",
            "JEIKCODE_LINUX_DESKTOP_FORMAT",
            "JEIKCODE_TEST_UNAME_S",
            "JEIKCODE_TEST_UNAME_M",
            "JEIKCODE_TEST_OPENWRT",
            "JEIKCODE_TEST_PROMPT_ANSWER",
            "JEIKCODE_TEST_SKIP_DESKTOP_EXEC",
            "JEIKCODE_TEST_PROCESSOR_ARCHITECTURE",
        ):
            env.pop(key, None)

        env.update(
            {
                "JEIKCODE_PREFIX": str(self.prefix),
                "JEIKCODE_HOME": str(self.root / "missing-home"),
                "HOME": str(self.home),
                "JEIKCODE_NO_PATH_UPDATE": "1",
            }
        )
        if not use_default_urls:
            env["JEIKCODE_MANIFEST_URL"] = f"{base_url}/{manifest}"
            env["JEIKCODE_DOWNLOAD_BASE"] = f"{base_url}/releases/download"

        if requested_version is None:
            env.pop("JEIKCODE_VERSION", None)
        else:
            env["JEIKCODE_VERSION"] = requested_version
        if uname_m is not None:
            env["JEIKCODE_TEST_UNAME_M"] = uname_m
            env["JEIKCODE_TEST_UNAME_S"] = uname_s or "Linux"
        elif uname_s is not None:
            env["JEIKCODE_TEST_UNAME_S"] = uname_s
        if processor_arch is not None:
            env["JEIKCODE_TEST_PROCESSOR_ARCHITECTURE"] = processor_arch
        if openwrt is not None:
            env["JEIKCODE_TEST_OPENWRT"] = openwrt
        if prompt_answer is not None:
            env["JEIKCODE_TEST_PROMPT_ANSWER"] = prompt_answer
        if skip_desktop_exec:
            env["JEIKCODE_TEST_SKIP_DESKTOP_EXEC"] = "1"
        if install_mode is not None:
            env["JEIKCODE_INSTALL_MODE"] = install_mode
        if linux_desktop_format is not None:
            env["JEIKCODE_LINUX_DESKTOP_FORMAT"] = linux_desktop_format
        if extra_env:
            env.update(extra_env)

        if os.name == "nt":
            env["PROCESSOR_ARCHITECTURE"] = architecture or arch
            env.pop("PROCESSOR_ARCHITEW6432", None)
            ps_bin = shutil.which("pwsh") or shutil.which("powershell") or "powershell"
            return subprocess.run(
                [
                    ps_bin,
                    "-NoProfile",
                    "-File",
                    str(REPO_ROOT / "scripts" / "install-self.ps1"),
                ],
                env=env,
                text=True,
                encoding="utf-8",
                errors="replace",
                capture_output=True,
                timeout=45,
            )

        return subprocess.run(
            ["sh", str(REPO_ROOT / "scripts" / "install-self.sh")],
            env=env,
            text=True,
            encoding="utf-8",
            errors="replace",
            capture_output=True,
            timeout=45,
        )

    def installed_path(self) -> Path:
        return self.prefix / ("jeikcode.exe" if os.name == "nt" else "jeikcode")

    def seed_existing_install(self) -> None:
        self.installed_path().write_bytes(b"KEEP")

    def assert_preserved_failure(self, result: subprocess.CompletedProcess[str]) -> None:
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.installed_path().read_bytes(), b"KEEP")

    def test_valid_pretty_manifest_installs_verified_payload(self) -> None:
        self.write_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Verified SHA256 and size", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    def test_valid_minified_manifest_honors_explicit_version(self) -> None:
        self.write_fixture(compact=True)
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, requested_version="9.9.9")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Verified SHA256 and size", result.stdout)

    def test_sha_mismatch_preserves_existing_install(self) -> None:
        self.write_fixture(hash_override="0" * 64)
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assert_preserved_failure(result)

    def test_size_mismatch_preserves_existing_install(self) -> None:
        _target, _ext, payload, _arch = self.target()
        self.write_fixture(size_override=len(payload) + 1)
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assert_preserved_failure(result)

    def test_missing_target_preserves_existing_install(self) -> None:
        self.write_fixture(include_target=False)
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assert_preserved_failure(result)

    def test_invalid_sha_metadata_preserves_existing_install(self) -> None:
        self.write_fixture(hash_override="not-a-sha256")
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assert_preserved_failure(result)

    def test_invalid_size_metadata_preserves_existing_install(self) -> None:
        self.write_fixture(size_override=0)
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base)
        self.assert_preserved_failure(result)

    def test_unreachable_manifest_has_no_version_fallback(self) -> None:
        self.write_fixture()
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, manifest="missing.json")
        self.assert_preserved_failure(result)

    def test_explicit_version_must_match_custom_manifest(self) -> None:
        self.write_fixture(version="v9.9.8")
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, requested_version=TAG)
        self.assert_preserved_failure(result)
        self.assertIn("manifest reports", result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX arch mapping")
    def test_armv7_userland_fails_with_64bit_message(self) -> None:
        self.write_fixture()
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, uname_m="armv7l")
        self.assert_preserved_failure(result)
        output = result.stdout + result.stderr
        self.assertIn("32-bit ARM userland is not supported", output)

    @unittest.skipIf(os.name == "nt", "POSIX arch mapping")
    def test_armv8l_userland_fails_with_64bit_message(self) -> None:
        self.write_fixture()
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, uname_m="armv8l")
        self.assert_preserved_failure(result)
        self.assertIn("32-bit ARM userland is not supported", result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX arch mapping")
    def test_mips_userland_fails_with_explicit_message(self) -> None:
        self.write_fixture()
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, uname_m="mips")
        self.assert_preserved_failure(result)
        self.assertIn("MIPS is not supported", result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX arch mapping")
    def test_aarch64_userland_downloads_linux_arm64_asset(self) -> None:
        arm_payload = b"#!/bin/sh\necho jeikcode-arm64-test\n"
        self.write_fixture(extra_binaries={"linux-arm64": arm_payload}, include_target=False)
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, uname_m="aarch64")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue(self.installed_path().is_file())
        self.assertIn("linux-arm64", result.stdout)

    @unittest.skipUnless(os.name == "nt", "PowerShell arch mapping")
    def test_arm32_processor_architecture_fails_closed(self) -> None:
        self.write_fixture()
        self.seed_existing_install()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, processor_arch="ARM")
        self.assert_preserved_failure(result)
        self.assertIn("Unsupported architecture", result.stdout + result.stderr)

    @unittest.skipUnless(os.name == "nt", "PowerShell compatibility-wrapper status propagation")
    def test_powershell_wrapper_propagates_explicit_exit_failure(self) -> None:
        self.write_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, architecture="MIPS64")
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Unsupported architecture", result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX compatibility-wrapper fallback")
    def test_remote_compat_wrapper_fails_when_fetch_fails(self) -> None:
        wrapper_dir = self.root / "wrapper-only"
        wrapper_dir.mkdir()
        wrapper = wrapper_dir / "install-self.sh"
        wrapper.write_bytes((REPO_ROOT / "scripts" / "install-self.sh").read_bytes())

        fake_bin = self.root / "fake-bin"
        fake_bin.mkdir()
        fake_curl = fake_bin / "curl"
        fake_curl.write_text("#!/bin/sh\nexit 22\n")
        fake_curl.chmod(0o755)
        env = os.environ.copy()
        env["PATH"] = f"{fake_bin}{os.pathsep}{env.get('PATH', '')}"
        result = subprocess.run(
            ["sh", str(wrapper)],
            env=env,
            text=True,
            errors="replace",
            capture_output=True,
            timeout=20,
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX piped compatibility-wrapper mode")
    def test_piped_compat_wrapper_never_executes_cwd_install_sh(self) -> None:
        cwd = self.root / "pipe-cwd"
        cwd.mkdir()
        sentinel = cwd / "cwd-installer-ran"
        local_installer = cwd / "install.sh"
        local_installer.write_text(
            "#!/bin/sh\nprintf ran > " + str(sentinel).replace(" ", "\\ ") + "\n"
        )
        local_installer.chmod(0o755)

        fake_bin = self.root / "fake-pipe-bin"
        fake_bin.mkdir()
        fake_curl = fake_bin / "curl"
        fake_curl.write_text("#!/bin/sh\nexit 22\n")
        fake_curl.chmod(0o755)
        env = os.environ.copy()
        env["PATH"] = f"{fake_bin}{os.pathsep}{env.get('PATH', '')}"
        result = subprocess.run(
            ["sh"],
            input=(REPO_ROOT / "scripts" / "install-self.sh").read_text(),
            cwd=cwd,
            env=env,
            text=True,
            errors="replace",
            capture_output=True,
            timeout=20,
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertFalse(sentinel.exists(), "piped wrapper executed cwd install.sh")

    @unittest.skipUnless(os.name == "nt", "Windows interactive Desktop/TUI prompt")
    def test_windows_x64_interactive_default_installs_desktop(self) -> None:
        self.write_fixture()
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                prompt_answer="<enter>",
                skip_desktop_exec=True,
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected Windows. Desktop app (includes TUI) is recommended.", result.stdout)
        self.assertIn(f"[test] Verified desktop installer: {filenames['windows-x64']}", result.stdout)
        self.assertFalse(self.installed_path().exists())

    @unittest.skipUnless(os.name == "nt", "Windows interactive Desktop/TUI prompt")
    def test_windows_x64_interactive_no_installs_tui_only(self) -> None:
        self.write_fixture()
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(base, prompt_answer="n")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected Windows. Desktop app (includes TUI) is recommended.", result.stdout)
        self.assertIn("Verified SHA256 and size for windows-x64", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipUnless(os.name == "nt", "Windows ARM64 has no desktop package")
    def test_windows_arm64_skips_desktop_prompt_and_installs_tui(self) -> None:
        arm_payload = b"MZ-fake-win-arm64\n"
        self.write_fixture(extra_binaries={"windows-arm64": arm_payload}, include_target=False)
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                processor_arch="ARM64",
                prompt_answer="<enter>",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("Desktop app (includes TUI) is recommended.", result.stdout)
        self.assertIn("Verified SHA256 and size for windows-arm64", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipUnless(os.name == "nt", "Windows desktop SHA verification")
    def test_windows_desktop_sha_mismatch_fails_closed(self) -> None:
        self.write_fixture()
        self.write_desktop_fixture(hash_overrides={"windows-x64": "0" * 64})
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                prompt_answer="y",
                skip_desktop_exec=True,
            )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("SHA256 mismatch", result.stdout + result.stderr)

    @unittest.skipUnless(os.name == "nt", "Windows unified mirror root")
    def test_windows_unified_mirror_root_serves_all_assets(self) -> None:
        self.write_fixture()
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            mirror = f"{base}/mirror/releases"
            res_tui = self.run_installer(
                base,
                use_default_urls=True,
                prompt_answer="n",
                extra_env={"JEIKCODE_MIRROR": mirror},
            )
            self.assertEqual(res_tui.returncode, 0, res_tui.stdout + res_tui.stderr)
            self.assertTrue(self.installed_path().is_file())
            self.assertIn(f"{mirror}/download/{TAG}/jeikcode-{TAG}-windows-x64.exe", res_tui.stdout)

            res_desktop = self.run_installer(
                base,
                use_default_urls=True,
                prompt_answer="y",
                skip_desktop_exec=True,
                extra_env={"JEIKCODE_MIRROR": mirror},
            )
            self.assertEqual(res_desktop.returncode, 0, res_desktop.stdout + res_desktop.stderr)
            self.assertIn(f"{mirror}/download/{TAG}/{filenames['windows-x64']}", res_desktop.stdout)

    @unittest.skipUnless(os.name == "nt", "Windows unified mirror template and GH proxy")
    def test_windows_unified_mirror_template_and_gh_proxy(self) -> None:
        self.write_fixture()
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            res_tpl = self.run_installer(
                base,
                use_default_urls=True,
                prompt_answer="y",
                skip_desktop_exec=True,
                extra_env={"JEIKCODE_MIRROR": f"{base}/proxy/{{url}}"},
            )
            self.assertEqual(res_tpl.returncode, 0, res_tpl.stdout + res_tpl.stderr)
            self.assertIn(
                f"{base}/proxy/https://github.com/jeikl/JeikCode/releases/download/{TAG}/{filenames['windows-x64']}",
                res_tpl.stdout,
            )

            res_proxy = self.run_installer(
                base,
                use_default_urls=True,
                prompt_answer="n",
                extra_env={"JEIKCODE_MIRROR": f"{base}/proxy"},
            )
            self.assertEqual(res_proxy.returncode, 0, res_proxy.stdout + res_proxy.stderr)
            self.assertIn(
                f"{base}/proxy/https://github.com/jeikl/JeikCode/releases/download/{TAG}/jeikcode-{TAG}-windows-x64.exe",
                res_proxy.stdout,
            )

    @unittest.skipIf(os.name == "nt", "POSIX macOS desktop prompt")
    def test_macos_interactive_default_installs_desktop(self) -> None:
        mac_payload = b"#!/bin/sh\necho jeikcode-mac\n"
        self.write_fixture(extra_binaries={"darwin-arm64": mac_payload}, include_target=False)
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Darwin",
                uname_m="arm64",
                prompt_answer="<enter>",
                skip_desktop_exec=True,
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected macOS. Desktop app (includes TUI) is recommended.", result.stdout)
        self.assertIn(f"[test] Verified desktop installer: {filenames['darwin-arm64-dmg']}", result.stdout)
        self.assertFalse(self.installed_path().exists())

    @unittest.skipIf(os.name == "nt", "POSIX macOS opt-out to TUI")
    def test_macos_interactive_no_installs_tui_only(self) -> None:
        mac_payload = b"#!/bin/sh\necho jeikcode-mac\n"
        self.write_fixture(extra_binaries={"darwin-arm64": mac_payload}, include_target=False)
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Darwin",
                uname_m="arm64",
                prompt_answer="n",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected macOS. Desktop app (includes TUI) is recommended.", result.stdout)
        self.assertIn("Verified SHA256 and size for darwin-arm64", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipIf(os.name == "nt", "POSIX Linux x64 prompt defaults to TUI")
    def test_linux_x64_interactive_default_installs_tui_only(self) -> None:
        linux_payload = b"#!/bin/sh\necho jeikcode-linux\n"
        self.write_fixture(extra_binaries={"linux-x64": linux_payload}, include_target=False)
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="x86_64",
                openwrt="0",
                prompt_answer="<enter>",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected Linux. TUI (accessible remotely) is recommended. Also install Desktop app?", result.stdout)
        self.assertIn("Verified SHA256 and size for linux-x64", result.stdout)
        self.assertNotIn("Reading desktop release manifest", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipIf(os.name == "nt", "POSIX Linux x64 opt-in installs TUI + desktop")
    def test_linux_x64_interactive_yes_installs_tui_and_desktop(self) -> None:
        linux_payload = b"#!/bin/sh\necho jeikcode-linux\n"
        self.write_fixture(extra_binaries={"linux-x64": linux_payload}, include_target=False)
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="x86_64",
                openwrt="0",
                prompt_answer="y",
                skip_desktop_exec=True,
                linux_desktop_format="deb",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Verified SHA256 and size for linux-x64", result.stdout)
        self.assertIn(f"[test] Verified desktop installer: {filenames['linux-x64-deb']}", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipIf(os.name == "nt", "POSIX Linux arm64 has no desktop package")
    def test_linux_arm64_skips_desktop_prompt_and_installs_tui(self) -> None:
        arm_payload = b"#!/bin/sh\necho jeikcode-arm64\n"
        self.write_fixture(extra_binaries={"linux-arm64": arm_payload}, include_target=False)
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="aarch64",
                openwrt="0",
                prompt_answer="y",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("Also install Desktop app?", result.stdout)
        self.assertIn("Verified SHA256 and size for linux-arm64", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipIf(os.name == "nt", "POSIX OpenWrt fixed TUI")
    def test_openwrt_x64_fixed_tui_no_desktop_prompt(self) -> None:
        linux_payload = b"#!/bin/sh\necho jeikcode-openwrt\n"
        self.write_fixture(extra_binaries={"linux-x64": linux_payload}, include_target=False)
        self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="x86_64",
                openwrt="1",
                prompt_answer="y",
            )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("Detected OpenWrt; installing TUI only.", result.stdout)
        self.assertNotIn("Also install Desktop app?", result.stdout)
        self.assertIn("Verified SHA256 and size for linux-x64", result.stdout)
        self.assertTrue(self.installed_path().is_file())

    @unittest.skipIf(os.name == "nt", "POSIX desktop SHA verification")
    def test_posix_desktop_sha_mismatch_fails_closed(self) -> None:
        mac_payload = b"#!/bin/sh\necho jeikcode-mac\n"
        self.write_fixture(extra_binaries={"darwin-arm64": mac_payload}, include_target=False)
        self.write_desktop_fixture(hash_overrides={"darwin-arm64-dmg": "0" * 64})
        with FixtureServer(self.server_root) as base:
            result = self.run_installer(
                base,
                uname_s="Darwin",
                uname_m="arm64",
                prompt_answer="y",
                skip_desktop_exec=True,
            )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("SHA256 mismatch", result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "POSIX unified mirror root and GH proxy")
    def test_posix_unified_mirror_root_and_gh_proxy(self) -> None:
        linux_payload = b"#!/bin/sh\necho jeikcode-linux\n"
        self.write_fixture(extra_binaries={"linux-x64": linux_payload}, include_target=False)
        filenames = self.write_desktop_fixture()
        with FixtureServer(self.server_root) as base:
            mirror = f"{base}/mirror/releases"
            res_mirror = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="x86_64",
                openwrt="0",
                prompt_answer="y",
                skip_desktop_exec=True,
                linux_desktop_format="appimage",
                use_default_urls=True,
                extra_env={"JEIKCODE_MIRROR": mirror},
            )
            self.assertEqual(res_mirror.returncode, 0, res_mirror.stdout + res_mirror.stderr)
            self.assertIn(f"{mirror}/download/{TAG}/jeikcode-{TAG}-linux-x64", res_mirror.stdout)
            self.assertIn(f"{mirror}/download/{TAG}/{filenames['linux-x64-appimage']}", res_mirror.stdout)

            res_proxy = self.run_installer(
                base,
                uname_s="Linux",
                uname_m="x86_64",
                openwrt="0",
                prompt_answer="<enter>",
                use_default_urls=True,
                extra_env={"JEIKCODE_MIRROR": f"{base}/proxy"},
            )
            self.assertEqual(res_proxy.returncode, 0, res_proxy.stdout + res_proxy.stderr)
            self.assertIn(
                f"{base}/proxy/https://github.com/jeikl/JeikCode/releases/download/{TAG}/jeikcode-{TAG}-linux-x64",
                res_proxy.stdout,
            )

    def _render_cf_install_ps1(self, upstream_text: str, request_url: str) -> str:
        node = shutil.which("node")
        if node:
            fn_path = REPO_ROOT / "functions" / "install.ps1.js"
            harness = (
                "import fs from 'node:fs';\n"
                "import { pathToFileURL } from 'node:url';\n"
                "const fnUrl = pathToFileURL(process.env.CF_FN_PATH).href;\n"
                "const upstreamBody = fs.readFileSync(process.env.UPSTREAM_PATH, 'utf8');\n"
                "globalThis.fetch = async () => new Response(upstreamBody, { status: 200 });\n"
                "const { onRequest } = await import(fnUrl);\n"
                "const resp = await onRequest({ request: new Request(process.env.REQ_URL) });\n"
                "if (!resp.ok) process.exit(2);\n"
                "process.stdout.write(await resp.text());\n"
            )
            upstream_file = self.root / "upstream-install.ps1"
            upstream_file.write_text(upstream_text, encoding="utf-8")
            env = os.environ.copy()
            env["CF_FN_PATH"] = str(fn_path)
            env["UPSTREAM_PATH"] = str(upstream_file)
            env["REQ_URL"] = request_url
            res = subprocess.run(
                [node, "--input-type=module", "-e", harness],
                env=env,
                text=True,
                encoding="utf-8",
                capture_output=True,
                timeout=20,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            return res.stdout

        origin = request_url.rsplit("/", 1)[0]
        raw = upstream_text.lstrip("\ufeff")
        inject_line = f'if (-not $env:JEIKCODE_MIRROR) {{ $env:JEIKCODE_MIRROR = "{origin}/releases" }}'
        return raw.replace("# __JEIKCODE_MIRROR_DEFAULT__", inject_line, 1)

    def test_windows_install_ps1_no_bom_and_cf_function_sync(self) -> None:
        ps1_bytes = (REPO_ROOT / "scripts" / "install.ps1").read_bytes()
        self.assertFalse(
            ps1_bytes.startswith(b"\xef\xbb\xbf"),
            "scripts/install.ps1 must not have a UTF-8 BOM (breaks irm ... | iex)",
        )
        ps1_bytes.decode("ascii")

        root_fn = (REPO_ROOT / "functions" / "install.ps1.js").read_text(encoding="utf-8")
        docs_fn = (REPO_ROOT / "docs-site" / "functions" / "install.ps1.js").read_text(encoding="utf-8")
        self.assertEqual(root_fn, docs_fn, "functions/install.ps1.js and docs-site/functions/install.ps1.js drifted")

        rendered = self._render_cf_install_ps1(
            (REPO_ROOT / "scripts" / "install.ps1").read_text(encoding="utf-8"),
            "https://jeikcode.top/install.ps1",
        )
        self.assertFalse(rendered.startswith("\ufeff"), "rendered /install.ps1 must not emit UTF-8 BOM")
        self.assertLess(rendered.index("param("), rendered.index("$env:JEIKCODE_MIRROR = \"https://jeikcode.top/releases\""))

        # Legacy upstream (with BOM and without marker) must still strip BOM and inject after param(...)
        legacy_upstream = "\ufeff# legacy\r\nparam(\r\n    [switch]$n\r\n)\r\n\r\n$ErrorActionPreference = \"Stop\"\r\n"
        legacy_rendered = self._render_cf_install_ps1(legacy_upstream, "https://jeikcode.top/install.ps1")
        self.assertFalse(legacy_rendered.startswith("\ufeff"))
        self.assertLess(legacy_rendered.index("param("), legacy_rendered.index("$env:JEIKCODE_MIRROR"))

    @unittest.skipUnless(os.name == "nt", "Windows irm | iex and scriptblock parameter execution")
    def test_windows_irm_iex_and_scriptblock_preserve_params_and_mirror(self) -> None:
        self.write_fixture()
        filenames = self.write_desktop_fixture()
        ps_bin = shutil.which("pwsh") or shutil.which("powershell") or "powershell"
        with FixtureServer(self.server_root) as base:
            served = self._render_cf_install_ps1(
                (REPO_ROOT / "scripts" / "install.ps1").read_text(encoding="utf-8"),
                f"{base}/install.ps1",
            )
            (self.server_root / "install.ps1").write_bytes(served.encode("utf-8"))

            base_env = os.environ.copy()
            for k in (
                "JEIKCODE_MANIFEST_URL",
                "JEIKCODE_DOWNLOAD_BASE",
                "JEIKCODE_MIRROR",
                "JEIKCODE_INSTALL_MODE",
                "JEIKCODE_INSTALL_DESKTOP",
                "JEIKCODE_NONINTERACTIVE",
                "JEIKCODE_TEST_PROMPT_ANSWER",
                "JEIKCODE_TEST_SKIP_DESKTOP_EXEC",
                "JEIKCODE_TEST_PROCESSOR_ARCHITECTURE",
                "PROCESSOR_ARCHITEW6432",
            ):
                base_env.pop(k, None)
            base_env.update(
                {
                    "JEIKCODE_PREFIX": str(self.prefix),
                    "JEIKCODE_HOME": str(self.root / "missing-home"),
                    "HOME": str(self.home),
                    "JEIKCODE_NO_PATH_UPDATE": "1",
                    "PROCESSOR_ARCHITECTURE": "AMD64",
                }
            )

            # 1) Interactive `irm ... | iex` choosing TUI (`n`)
            env_iex = dict(base_env, JEIKCODE_TEST_PROMPT_ANSWER="n")
            res_iex = subprocess.run(
                [ps_bin, "-NoProfile", "-Command", f"irm '{base}/install.ps1' | iex"],
                env=env_iex,
                text=True,
                encoding="utf-8",
                errors="replace",
                capture_output=True,
                timeout=45,
            )
            self.assertEqual(res_iex.returncode, 0, res_iex.stdout + res_iex.stderr)
            self.assertNotIn("CommandNotFoundException", res_iex.stderr)
            self.assertIn("Detected Windows. Desktop app (includes TUI) is recommended.", res_iex.stdout)
            self.assertIn(f"{base}/releases/download/{TAG}/jeikcode-{TAG}-windows-x64.exe", res_iex.stdout)
            self.assertTrue(self.installed_path().is_file())

            # 2) Non-interactive `& ([scriptblock]::Create((irm ...))) -y`
            env_sb = dict(base_env, JEIKCODE_TEST_SKIP_DESKTOP_EXEC="1")
            res_y = subprocess.run(
                [
                    ps_bin,
                    "-NoProfile",
                    "-Command",
                    f"& ([scriptblock]::Create((irm '{base}/install.ps1'))) -y",
                ],
                env=env_sb,
                text=True,
                encoding="utf-8",
                errors="replace",
                capture_output=True,
                timeout=45,
            )
            self.assertEqual(res_y.returncode, 0, res_y.stdout + res_y.stderr)
            self.assertNotIn("CommandNotFoundException", res_y.stderr)
            self.assertIn(f"{base}/releases/download/{TAG}/{filenames['windows-x64']}", res_y.stdout)
            self.assertIn(f"[test] Verified desktop installer: {filenames['windows-x64']}", res_y.stdout)

    @unittest.skipUnless(os.name == "nt", "Windows desktop installer WaitForExit must not hang on launched GUI child")
    def test_windows_desktop_installer_returns_without_waiting_for_launched_child(self) -> None:
        self.write_fixture()
        version = TAG.lstrip("v")
        setup_name = f"JeikCode.Desktop_{version}_x64-setup.exe"
        fake_setup_src = self.root / "fake-setup.exe"
        pid_file = self.root / "child.pid"
        temp_dir = self.root / "tmp"
        temp_dir.mkdir(exist_ok=True)
        ps_bin = shutil.which("pwsh") or shutil.which("powershell") or "powershell"
        build_ps = shutil.which("powershell") or ps_bin

        build_cmd = f"""
$code = @'
using System;
using System.Diagnostics;
using System.IO;
public class FakeDesktopSetup {{
    public static void Main() {{
        var psi = new ProcessStartInfo("powershell.exe", "-NoProfile -WindowStyle Hidden -Command Start-Sleep -Seconds 30");
        psi.UseShellExecute = false;
        psi.CreateNoWindow = true;
        var child = Process.Start(psi);
        var pidPath = Environment.GetEnvironmentVariable("JEIKCODE_TEST_CHILD_PID_FILE");
        if (!string.IsNullOrEmpty(pidPath)) {{
            File.WriteAllText(pidPath, child.Id.ToString());
        }}
    }}
}}
'@
Add-Type -TypeDefinition $code -OutputAssembly '{fake_setup_src}' -OutputType WindowsApplication
"""
        build_res = subprocess.run(
            [build_ps, "-NoProfile", "-Command", build_cmd],
            text=True,
            encoding="utf-8",
            capture_output=True,
            timeout=30,
        )
        self.assertEqual(build_res.returncode, 0, build_res.stdout + build_res.stderr)

        setup_bytes = fake_setup_src.read_bytes()
        asset_path = self.server_root / "releases" / "download" / TAG / setup_name
        asset_path.parent.mkdir(parents=True, exist_ok=True)
        asset_path.write_bytes(setup_bytes)
        desktop_manifest = {
            "version": version,
            "notes": "test",
            "pub_date": "2026-10-05T00:00:00Z",
            "platforms": {},
            "installers": {
                "windows-x64": {
                    "url": f"https://github.com/jeikl/JeikCode/releases/download/{TAG}/{setup_name}",
                    "filename": setup_name,
                    "sha256": sha256(setup_bytes),
                    "size": len(setup_bytes),
                }
            },
        }
        desktop_text = json.dumps(desktop_manifest, indent=2) + "\n"
        (self.server_root / "releases" / "download" / TAG / "desktop-updater.json").write_text(desktop_text)

        try:
            with FixtureServer(self.server_root) as base:
                served = self._render_cf_install_ps1(
                    (REPO_ROOT / "scripts" / "install.ps1").read_text(encoding="utf-8"),
                    f"{base}/install.ps1",
                )
                (self.server_root / "install.ps1").write_bytes(served.encode("utf-8"))
                env = os.environ.copy()
                for k in (
                    "JEIKCODE_MANIFEST_URL",
                    "JEIKCODE_DOWNLOAD_BASE",
                    "JEIKCODE_MIRROR",
                    "JEIKCODE_INSTALL_MODE",
                    "JEIKCODE_INSTALL_DESKTOP",
                    "JEIKCODE_NONINTERACTIVE",
                    "JEIKCODE_TEST_PROMPT_ANSWER",
                    "JEIKCODE_TEST_SKIP_DESKTOP_EXEC",
                    "JEIKCODE_TEST_PROCESSOR_ARCHITECTURE",
                    "PROCESSOR_ARCHITEW6432",
                ):
                    env.pop(k, None)
                env.update(
                    {
                        "JEIKCODE_PREFIX": str(self.prefix),
                        "JEIKCODE_HOME": str(self.root / "missing-home"),
                        "HOME": str(self.home),
                        "TEMP": str(temp_dir),
                        "TMP": str(temp_dir),
                        "JEIKCODE_NO_PATH_UPDATE": "1",
                        "PROCESSOR_ARCHITECTURE": "AMD64",
                        "JEIKCODE_TEST_CHILD_PID_FILE": str(pid_file),
                    }
                )
                t0 = time.monotonic()
                res = subprocess.run(
                    [ps_bin, "-NoProfile", "-Command", f"& ([scriptblock]::Create((irm '{base}/install.ps1'))) -y"],
                    env=env,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    capture_output=True,
                    timeout=20,
                )
                elapsed = time.monotonic() - t0
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            self.assertLess(elapsed, 20.0)
            self.assertIn("Installed: JeikCode Desktop (includes jeikcode CLI/TUI in PATH).", res.stdout)
            self.assertFalse((temp_dir / setup_name).exists())
        finally:
            if pid_file.is_file():
                try:
                    os.kill(int(pid_file.read_text().strip()), signal.SIGTERM)
                except OSError:
                    pass


if __name__ == "__main__":
    unittest.main(verbosity=2)
