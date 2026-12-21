"""Tests for packaging metadata, Arch PKGBUILD, and non-root user installer."""

from __future__ import annotations

import os
import pathlib
import shutil
import subprocess
import tempfile
import tomllib
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
PYPROJECT_PATH = REPO_ROOT / "pyproject.toml"
PKGBUILD_PATH = REPO_ROOT / "packaging" / "PKGBUILD"
PKGBUILD_GUI_PATH = REPO_ROOT / "packaging" / "PKGBUILD-gui"
INSTALL_SCRIPT_PATH = REPO_ROOT / "packaging" / "install-user.sh"
CLI_ENTRYPOINT = REPO_ROOT / "c989mctl"
DESKTOP_ENTRY_PATH = REPO_ROOT / "rust" / "assets" / "c989m.desktop"
FONT_LICENSES_PATH = REPO_ROOT / "rust" / "assets" / "fonts" / "LICENSES.txt"


class TestPyprojectMetadata(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(PYPROJECT_PATH.is_file(), "pyproject.toml must exist")
        with PYPROJECT_PATH.open("rb") as fh:
            self.data = tomllib.load(fh)

    def test_pep621_project_fields(self) -> None:
        project = self.data["project"]
        self.assertEqual(project["name"], "c989m-linux")
        self.assertEqual(project["version"], "1.2.0")
        self.assertIn("Cloud Nine C989M", project["description"])
        self.assertIn("firmware updater", project["description"])
        self.assertIn("Development Status :: 5 - Production/Stable", project["classifiers"])
        self.assertEqual(project["readme"], "README.md")
        self.assertEqual(project["license"], "MIT")
        self.assertEqual(project["requires-python"], ">=3.11")
        self.assertEqual(project["dependencies"], [])
        urls = project["urls"]
        self.assertEqual(urls["Homepage"], "https://github.com/bortloff/c989m-linux")
        self.assertEqual(urls["Repository"], "https://github.com/bortloff/c989m-linux")
        self.assertEqual(urls["Issues"], "https://github.com/bortloff/c989m-linux/issues")

    def test_console_script_entrypoint(self) -> None:
        scripts = self.data["project"]["scripts"]
        self.assertEqual(scripts.get("c989mctl"), "c989m.cli:main")

    def test_build_system_and_package_discovery(self) -> None:
        build_system = self.data["build-system"]
        self.assertEqual(build_system["build-backend"], "setuptools.build_meta")
        self.assertTrue(
            any(req.startswith("setuptools") for req in build_system["requires"]),
            "build-system.requires should include setuptools",
        )

        find_cfg = self.data["tool"]["setuptools"]["packages"]["find"]
        self.assertTrue(
            any(pat.startswith("c989m") for pat in find_cfg["include"]),
            "setuptools package discovery must include c989m",
        )
        excludes = set(find_cfg["exclude"])
        for unwanted in ("tests*", "backups*", "packaging*", "hypr*", "examples*"):
            self.assertIn(unwanted, excludes)


class TestArchPkgbuild(unittest.TestCase):
    def test_pkgbuild_exists_and_passes_bash_syntax(self) -> None:
        self.assertTrue(PKGBUILD_PATH.is_file(), "packaging/PKGBUILD must exist")
        res = subprocess.run(
            ["bash", "-n", str(PKGBUILD_PATH)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, msg=f"bash -n failed: {res.stderr}")

    def test_pkgbuild_declares_expected_metadata_and_artifacts(self) -> None:
        text = PKGBUILD_PATH.read_text(encoding="utf-8")
        for expected in (
            "pkgname=c989m-linux",
            "pkgver=1.2.0",
            "pkgrel=1",
            "arch=('any')",
            'url="https://github.com/bortloff/c989m-linux"',
            "license=('MIT' 'GPL-2.0-only')",
            "'python>=3.11'",
            "--exclude='rust/target'",
            "--exclude='.venv'",
            "python-build",
            "python-installer",
            "python-setuptools",
            "python-wheel",
            "udev-hid-bpf",
            "hyprland",
            "python -m build --wheel --no-isolation",
            "python -m unittest discover -s tests",
            'python -m installer --destdir="$pkgdir" dist/*.whl',
            "/usr/lib/udev/rules.d/70-c989m.rules",
            "/usr/share/c989m-linux/bpf/0010-CloudNine__C989M.bpf.c",
            "bpf/*.h",
            "$pkgdir/usr/share/c989m-linux/bpf/",
            "$pkgdir/usr/share/licenses/${pkgname}/LICENSE",
            "$pkgdir/usr/share/doc/${pkgname}/README.md",
            "/usr/share/doc/c989m-linux/examples/profile.toml",
            "/usr/share/doc/c989m-linux/PROTOCOL.md",
            "/usr/share/doc/c989m-linux/hypr/c989m.lua",
            "/usr/share/doc/c989m-linux/hypr/README.md",
            "$pkgdir/usr/share/c989m-linux/hypr/c989m-hook.sh",
        ):
            self.assertIn(expected, text)


class TestArchPkgbuildGui(unittest.TestCase):
    def test_pkgbuild_gui_exists_and_passes_bash_syntax(self) -> None:
        self.assertTrue(PKGBUILD_GUI_PATH.is_file(), "packaging/PKGBUILD-gui must exist")
        res = subprocess.run(
            ["bash", "-n", str(PKGBUILD_GUI_PATH)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, msg=f"bash -n failed: {res.stderr}")

    def test_pkgbuild_gui_declares_expected_metadata_and_artifacts(self) -> None:
        text = PKGBUILD_GUI_PATH.read_text(encoding="utf-8")
        for expected in (
            "pkgname=c989m-gui",
            "pkgver=1.2.0",
            "pkgrel=1",
            'url="https://github.com/bortloff/c989m-linux"',
            "license=('MIT' 'OFL-1.1' 'LicenseRef-Bitstream-Vera')",
            "'gcc-libs'",
            "'glibc'",
            "'libglvnd'",
            "'libxkbcommon'",
            "'systemd-libs'",
            "'wayland'",
            "'cargo'",
            "'lld'",
            "'libx11: X11 session support (when built with --features x11)'",
            "xdg-desktop-portal",
            "c989m-linux",
            "udev-hid-bpf",
            'cargo fetch --locked --target "$(rustc -vV | sed -n \'s/host: //p\')"',
            "export CARGO_TARGET_DIR=target",
            "cargo build --release --locked -p c989m-gui",
            "cargo test --workspace --locked",
            "rust/target/release/c989m-gui",
            "$pkgdir/usr/bin/c989m-gui",
            "$pkgdir/usr/share/applications/c989m.desktop",
            "$pkgdir/usr/share/licenses/${pkgname}/LICENSE",
            "$pkgdir/usr/share/licenses/${pkgname}/FONT-LICENSES.txt",
        ):
            self.assertIn(expected, text)
        self.assertGreaterEqual(
            text.count("export CARGO_TARGET_DIR=target"),
            2,
            "CARGO_TARGET_DIR=target must be exported in both build() and check()",
        )

    def test_desktop_entry_asset_exists_and_is_valid(self) -> None:
        self.assertTrue(DESKTOP_ENTRY_PATH.is_file(), "rust/assets/c989m.desktop must exist")
        text = DESKTOP_ENTRY_PATH.read_text(encoding="utf-8")
        for expected in (
            "[Desktop Entry]",
            "Type=Application",
            "Exec=c989m-gui",
            "firmware",
            "Categories=Settings;HardwareSettings;",
        ):
            self.assertIn(expected, text)

    def test_font_licenses_asset_uses_lf_line_endings_only(self) -> None:
        self.assertTrue(FONT_LICENSES_PATH.is_file(), "rust/assets/fonts/LICENSES.txt must exist")
        raw = FONT_LICENSES_PATH.read_bytes()
        self.assertNotIn(b"\r", raw, "LICENSES.txt must use LF line endings only (no CR)")


class TestInstallUserScript(unittest.TestCase):
    def test_script_is_executable_and_passes_bash_syntax(self) -> None:
        self.assertTrue(INSTALL_SCRIPT_PATH.is_file(), "packaging/install-user.sh must exist")
        self.assertTrue(
            os.access(INSTALL_SCRIPT_PATH, os.X_OK),
            "packaging/install-user.sh must be executable",
        )
        res = subprocess.run(
            ["bash", "-n", str(INSTALL_SCRIPT_PATH)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(res.returncode, 0, msg=f"bash -n failed: {res.stderr}")

    def test_script_never_executes_sudo(self) -> None:
        for lineno, line in enumerate(INSTALL_SCRIPT_PATH.read_text(encoding="utf-8").splitlines(), 1):
            stripped = line.lstrip()
            if stripped.startswith("#") or stripped.startswith("echo "):
                continue
            self.assertFalse(
                stripped.startswith("sudo "),
                msg=f"install-user.sh must never execute sudo (line {lineno}: {line})",
            )

    def test_end_to_end_dry_run_install_invoke_and_uninstall(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            prefix = tmp_path / "user-bin"
            target = prefix / "c989mctl"

            # 1. --dry-run creates nothing
            dry = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--dry-run"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(dry.returncode, 0, msg=dry.stderr)
            self.assertIn("[dry-run]", dry.stdout)
            self.assertFalse(prefix.exists(), "--dry-run must not create prefix directory")
            self.assertFalse(target.exists(), "--dry-run must not create symlink")

            # 2. Install creates symlink pointing to repo's c989mctl
            inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(inst.returncode, 0, msg=inst.stderr)
            self.assertTrue(target.is_symlink(), "c989mctl should be installed as a symlink")
            self.assertEqual(target.resolve(), CLI_ENTRYPOINT.resolve())

            # 3. Re-running install is idempotent
            reinst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(reinst.returncode, 0, msg=reinst.stderr)
            self.assertIn("already up to date", reinst.stdout)

            # 4. Invoke symlinked c989mctl from an unrelated cwd (/tmp) with PYTHONPATH unset
            clean_env = {k: v for k, v in os.environ.items() if k != "PYTHONPATH"}
            cli_res = subprocess.run(
                [str(target), "keys", "--lookup", "M1"],
                cwd="/tmp",
                env=clean_env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(
                cli_res.returncode,
                0,
                msg=f"Symlinked c989mctl failed from /tmp:\nstdout={cli_res.stdout}\nstderr={cli_res.stderr}",
            )
            self.assertIn("M1", cli_res.stdout)
            self.assertIn("17", cli_res.stdout)

            # 5. --uninstall --dry-run keeps symlink intact
            uninst_dry = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--uninstall", "--dry-run"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst_dry.returncode, 0, msg=uninst_dry.stderr)
            self.assertTrue(target.is_symlink())

            # 6. --uninstall removes the symlink
            uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--uninstall"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst.returncode, 0, msg=uninst.stderr)
            self.assertFalse(target.exists())
            self.assertFalse(target.is_symlink())

            # 7. --uninstall again is a clean no-op
            uninst_again = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--uninstall"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst_again.returncode, 0, msg=uninst_again.stderr)

    def test_refuses_to_overwrite_or_remove_unrelated_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            prefix = pathlib.Path(tmp) / "bin"
            prefix.mkdir()
            target = prefix / "c989mctl"
            target.write_text("#!/bin/sh\necho custom\n", encoding="utf-8")

            inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(inst.returncode, 0)
            self.assertTrue(target.is_file() and not target.is_symlink())

            uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--uninstall"],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(uninst.returncode, 0)
            self.assertTrue(target.is_file())

    def test_diagnostics_report_missing_and_present_os_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            prefix = tmp_path / "bin"
            etc_udev = tmp_path / "etc_udev"
            lib_udev = tmp_path / "lib_udev"
            bpf_dir = tmp_path / "bpf"
            etc_udev.mkdir()
            lib_udev.mkdir()
            bpf_dir.mkdir()

            env = os.environ.copy()
            env["C989M_UDEV_ETC_DIR"] = str(etc_udev)
            env["C989M_UDEV_LIB_DIR"] = str(lib_udev)
            env["C989M_BPF_DIR"] = str(bpf_dir)

            # Missing both -> prints manual instructions
            res_missing = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_missing.returncode, 0, msg=res_missing.stderr)
            self.assertIn("[missing] udev rule", res_missing.stdout)
            self.assertIn("udevadm control --reload-rules", res_missing.stdout)
            self.assertIn("[missing] C989M HID-BPF", res_missing.stdout)
            self.assertIn("udev-hid-bpf install", res_missing.stdout)

            # Present both -> prints [ok] and omits manual install commands
            (lib_udev / "70-c989m.rules").write_text("# test\n", encoding="utf-8")
            (bpf_dir / "0010-CloudNine__C989M.bpf.o").write_bytes(b"ELF")

            res_ok = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_ok.returncode, 0, msg=res_ok.stderr)
            self.assertIn("[ok] udev rule installed:", res_ok.stdout)
            self.assertIn("[ok] HID-BPF descriptor patch installed:", res_ok.stdout)
            self.assertNotIn("udevadm control --reload-rules", res_ok.stdout)
            self.assertNotIn("udev-hid-bpf install", res_ok.stdout)

    def test_gui_dry_run_and_missing_binary_handling(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            home = pathlib.Path(tmp) / "home"
            home.mkdir()
            missing_bin = pathlib.Path(tmp) / "nonexistent-c989m-gui"

            env = {k: v for k, v in os.environ.items() if k not in ("XDG_BIN_HOME", "XDG_DATA_HOME")}
            env["HOME"] = str(home)
            env["C989M_GUI_BIN"] = str(missing_bin)

            # --gui --dry-run succeeds even if GUI binary is not yet built and creates nothing
            dry = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(dry.returncode, 0, msg=dry.stderr)
            self.assertIn("[dry-run]", dry.stdout)
            self.assertIn("cargo build --release -p c989m-gui", dry.stdout)
            self.assertIn(str(home / ".local" / "bin" / "c989m-gui"), dry.stdout)
            self.assertIn(str(home / ".local" / "share" / "applications" / "c989m.desktop"), dry.stdout)
            self.assertFalse((home / ".local").exists(), "--dry-run must not create directories or symlinks")

            # Without --dry-run, missing GUI binary fails cleanly with helpful build hint
            fail = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(fail.returncode, 0)
            self.assertIn("cargo build --release -p c989m-gui", fail.stderr)
            self.assertFalse((home / ".local" / "bin" / "c989mctl").exists())
            self.assertFalse((home / ".local" / "bin" / "c989m-gui").exists())

    def test_gui_temp_home_install_and_uninstall_round_trip(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            home = tmp_path / "home"
            home.mkdir()
            fake_gui = tmp_path / "c989m-gui"
            fake_gui.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            fake_gui.chmod(0o755)

            env = {k: v for k, v in os.environ.items() if k not in ("XDG_BIN_HOME", "XDG_DATA_HOME")}
            env["HOME"] = str(home)
            env["C989M_GUI_BIN"] = str(fake_gui)

            bin_cli = home / ".local" / "bin" / "c989mctl"
            bin_gui = home / ".local" / "bin" / "c989m-gui"
            desktop = home / ".local" / "share" / "applications" / "c989m.desktop"

            # 1. Install --gui into temp HOME
            inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(inst.returncode, 0, msg=inst.stderr)
            self.assertTrue(bin_cli.is_symlink())
            self.assertEqual(bin_cli.resolve(), CLI_ENTRYPOINT.resolve())
            self.assertTrue(bin_gui.is_symlink())
            self.assertEqual(bin_gui.resolve(), fake_gui.resolve())
            self.assertTrue(desktop.is_file() and not desktop.is_symlink())
            desktop_text = desktop.read_text(encoding="utf-8")
            self.assertIn(f"\nExec={bin_gui}\n", desktop_text)
            self.assertNotIn("\nExec=c989m-gui\n", desktop_text)
            if shutil.which("desktop-file-validate"):
                val = subprocess.run(
                    ["desktop-file-validate", str(desktop)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(
                    val.returncode,
                    0,
                    msg=f"desktop-file-validate failed:\nstdout={val.stdout}\nstderr={val.stderr}",
                )

            # 2. Idempotent re-install
            reinst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(reinst.returncode, 0, msg=reinst.stderr)
            self.assertIn("already up to date", reinst.stdout)
            self.assertIn("Desktop entry already up to date", reinst.stdout)

            # 3. --gui --uninstall --dry-run keeps symlinks and desktop file intact
            uninst_dry = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall", "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst_dry.returncode, 0, msg=uninst_dry.stderr)
            self.assertTrue(bin_gui.is_symlink())
            self.assertTrue(desktop.is_file() and not desktop.is_symlink())

            # 4. --gui --uninstall removes symlinks and managed desktop file cleanly
            uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst.returncode, 0, msg=uninst.stderr)
            self.assertFalse(bin_cli.exists() or bin_cli.is_symlink())
            self.assertFalse(bin_gui.exists() or bin_gui.is_symlink())
            self.assertFalse(desktop.exists() or desktop.is_symlink())

            # 5. Re-running --gui --uninstall is a clean no-op
            uninst_again = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst_again.returncode, 0, msg=uninst_again.stderr)

    def test_gui_refuses_to_clobber_regular_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            home = tmp_path / "home"
            bin_dir = home / ".local" / "bin"
            app_dir = home / ".local" / "share" / "applications"
            bin_dir.mkdir(parents=True)
            app_dir.mkdir(parents=True)

            fake_gui = tmp_path / "c989m-gui"
            fake_gui.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            fake_gui.chmod(0o755)

            env = {k: v for k, v in os.environ.items() if k not in ("XDG_BIN_HOME", "XDG_DATA_HOME")}
            env["HOME"] = str(home)
            env["C989M_GUI_BIN"] = str(fake_gui)

            # Regular file at c989m-gui blocks install and uninstall
            regular_gui = bin_dir / "c989m-gui"
            regular_gui.write_text("#!/bin/sh\necho custom\n", encoding="utf-8")
            res_inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_inst.returncode, 0)
            self.assertTrue(regular_gui.is_file() and not regular_gui.is_symlink())
            self.assertFalse((bin_dir / "c989mctl").exists(), "pre-flight failure must not leave partial install")

            res_uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_uninst.returncode, 0)
            self.assertTrue(regular_gui.is_file() and not regular_gui.is_symlink())

            # Remove regular gui file, test regular desktop file blocks install and uninstall
            regular_gui.unlink()
            regular_desktop = app_dir / "c989m.desktop"
            regular_desktop.write_text("[Desktop Entry]\nName=Custom\n", encoding="utf-8")

            res_inst_desk = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_inst_desk.returncode, 0)
            self.assertTrue(regular_desktop.is_file() and not regular_desktop.is_symlink())
            self.assertFalse((bin_dir / "c989m-gui").exists())

            res_uninst_desk = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_uninst_desk.returncode, 0)
            self.assertTrue(regular_desktop.is_file() and not regular_desktop.is_symlink())

            # Install cleanly, then locally edit the generated desktop file:
            # installer must refuse both overwrite and uninstall.
            regular_desktop.unlink()
            res_clean_inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_clean_inst.returncode, 0, msg=res_clean_inst.stderr)
            edited_text = regular_desktop.read_text(encoding="utf-8") + "# User custom edit\n"
            regular_desktop.write_text(edited_text, encoding="utf-8")

            res_reinst_edited = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_reinst_edited.returncode, 0)
            self.assertEqual(regular_desktop.read_text(encoding="utf-8"), edited_text)

            res_uninst_edited = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_uninst_edited.returncode, 0)
            self.assertTrue(regular_desktop.is_file())
            self.assertEqual(regular_desktop.read_text(encoding="utf-8"), edited_text)

    def test_gui_desktop_legacy_symlink_upgrade_uninstall_and_spaces_in_prefix(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            home = tmp_path / "home"
            app_dir = home / ".local" / "share" / "applications"
            app_dir.mkdir(parents=True)
            fake_gui = tmp_path / "c989m-gui"
            fake_gui.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            fake_gui.chmod(0o755)

            env = {k: v for k, v in os.environ.items() if k not in ("XDG_BIN_HOME", "XDG_DATA_HOME")}
            env["HOME"] = str(home)
            env["C989M_GUI_BIN"] = str(fake_gui)

            desktop = app_dir / "c989m.desktop"
            orig_asset = DESKTOP_ENTRY_PATH.read_bytes()

            # 1. Legacy symlink to repo asset is cleanly uninstalled
            desktop.symlink_to(DESKTOP_ENTRY_PATH)
            res_uninst_legacy = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_uninst_legacy.returncode, 0, msg=res_uninst_legacy.stderr)
            self.assertFalse(desktop.exists() or desktop.is_symlink())

            # 2. Legacy symlink is preserved under --dry-run, then upgraded to generated file on --gui
            desktop.symlink_to(DESKTOP_ENTRY_PATH)
            res_dry_upgrade = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_dry_upgrade.returncode, 0, msg=res_dry_upgrade.stderr)
            self.assertTrue(desktop.is_symlink(), "--dry-run must not replace legacy symlink")

            res_upgrade = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_upgrade.returncode, 0, msg=res_upgrade.stderr)
            self.assertTrue(desktop.is_file() and not desktop.is_symlink())
            bin_gui = home / ".local" / "bin" / "c989m-gui"
            self.assertIn(f"\nExec={bin_gui}\n", desktop.read_text(encoding="utf-8"))
            self.assertEqual(
                DESKTOP_ENTRY_PATH.read_bytes(),
                orig_asset,
                "Upgrading legacy symlink must never overwrite repo asset",
            )

            # 3. Updating --prefix (with spaces!) updates the managed desktop file cleanly and passes validator
            spaced_prefix = tmp_path / "my apps" / "bin"
            res_spaced = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(spaced_prefix), "--gui"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_spaced.returncode, 0, msg=res_spaced.stderr)
            spaced_gui = spaced_prefix / "c989m-gui"
            self.assertIn(f'\nExec="{spaced_gui}"\n', desktop.read_text(encoding="utf-8"))
            if shutil.which("desktop-file-validate"):
                val = subprocess.run(
                    ["desktop-file-validate", str(desktop)],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                self.assertEqual(val.returncode, 0, msg=f"{val.stdout}\n{val.stderr}")

            res_uninst_spaced = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(spaced_prefix), "--gui", "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_uninst_spaced.returncode, 0, msg=res_uninst_spaced.stderr)
            self.assertFalse(desktop.exists() or desktop.is_symlink())

    def test_unset_home_handles_help_explicit_prefix_and_missing_home_error(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            prefix = pathlib.Path(tmp) / "custom-bin"
            env = {
                k: v
                for k, v in os.environ.items()
                if k not in ("HOME", "XDG_BIN_HOME", "XDG_DATA_HOME")
            }

            # --help works even when HOME is unset
            res_help = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--help"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_help.returncode, 0, msg=res_help.stderr)
            self.assertIn("Usage:", res_help.stdout)

            # Explicit --prefix (without --gui) works end-to-end when HOME is unset
            res_dry = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_dry.returncode, 0, msg=res_dry.stderr)
            self.assertIn("[dry-run]", res_dry.stdout)

            res_inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix)],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_inst.returncode, 0, msg=res_inst.stderr)
            target = prefix / "c989mctl"
            self.assertTrue(target.is_symlink())
            self.assertEqual(target.resolve(), CLI_ENTRYPOINT.resolve())

            res_uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--uninstall"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res_uninst.returncode, 0, msg=res_uninst.stderr)
            self.assertFalse(target.exists() or target.is_symlink())

            # Default prefix without HOME or XDG_BIN_HOME fails with clear error (not unbound variable)
            res_no_home = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_no_home.returncode, 0)
            self.assertIn("HOME", res_no_home.stderr)
            self.assertNotIn("unbound variable", res_no_home.stderr)

            # --gui with --prefix but without HOME or XDG_DATA_HOME fails cleanly
            res_gui_no_home = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--prefix", str(prefix), "--gui", "--dry-run"],
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertNotEqual(res_gui_no_home.returncode, 0)
            self.assertIn("HOME", res_gui_no_home.stderr)
            self.assertNotIn("unbound variable", res_gui_no_home.stderr)

    def test_relative_gui_bin_creates_absolute_symlink_and_uninstalls_via_alias(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = pathlib.Path(tmp)
            home = tmp_path / "home"
            work = tmp_path / "work"
            rel_dir = work / "rel"
            home.mkdir()
            rel_dir.mkdir(parents=True)

            fake_gui = rel_dir / "c989m-gui"
            fake_gui.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            fake_gui.chmod(0o755)

            alias_dir = work / "alias"
            alias_dir.symlink_to(rel_dir)

            env = {
                k: v
                for k, v in os.environ.items()
                if k not in ("XDG_BIN_HOME", "XDG_DATA_HOME")
            }
            env["HOME"] = str(home)
            env["C989M_GUI_BIN"] = "rel/c989m-gui"

            # Install using a relative C989M_GUI_BIN path from work/
            inst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui"],
                cwd=str(work),
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(inst.returncode, 0, msg=inst.stderr)

            bin_gui = home / ".local" / "bin" / "c989m-gui"
            self.assertTrue(bin_gui.is_symlink())
            raw_link_target = os.readlink(bin_gui)
            self.assertTrue(
                os.path.isabs(raw_link_target),
                f"Expected absolute symlink target, got relative: {raw_link_target!r}",
            )
            self.assertTrue(bin_gui.exists(), "GUI symlink must not be dangling")
            self.assertEqual(bin_gui.resolve(), fake_gui.resolve())

            # Uninstall from an unrelated cwd using a symlinked path segment
            env_alias = dict(env)
            env_alias["C989M_GUI_BIN"] = str(alias_dir / "c989m-gui")
            uninst = subprocess.run(
                [str(INSTALL_SCRIPT_PATH), "--gui", "--uninstall"],
                cwd="/tmp",
                env=env_alias,
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(uninst.returncode, 0, msg=uninst.stderr)
            self.assertFalse(bin_gui.exists() or bin_gui.is_symlink())


if __name__ == "__main__":
    unittest.main()
