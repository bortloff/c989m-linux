# Cloud Nine C989M — Execution Tasks (`v1.0` Foundation & `v1.1` Firmware Suite)

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → [DESIGN.md](DESIGN.md) → [IMPLEMENTATION.md](IMPLEMENTATION.md) → [RUST_BLUEPRINT.md](RUST_BLUEPRINT.md) → **TASKS.md** · Hardware wire reference: [../PROTOCOL.md](../PROTOCOL.md)
- **Execution Model:** Hybrid Contract-First + Disjoint Multi-Agent Waves + Read-Only Observer Code/Visual/Dependency Audit Gates (at most 3 cohesive parallel specialists per wave, strictly disjoint file ownership, zero merge conflicts by construction).
- **Status:** Part I Completed (`v1.0` Foundation) · Part II Completed (`v1.1` Firmware Update, `0c45:7040` BootROM Recovery, `--licenses`, Verification-Scaffolding Cleanup & Dependency Audit)

---

## Part I — Completed `v1.0` Foundation (`[x]` Waves 0–3)

<details>
<summary><strong>Expand completed v1.0 execution waves (Cargo workspace, 5-table runtime protocol, 114-key split ergonomic GUI, TOML/JSON profiles &amp; Arch/user packaging)</strong></summary>

- [x] **Wave 0 — Workspace Scaffold, Frozen Contracts & Shared UI Kit (`T0.1`–`T0.5`):** MIT `LICENSE`, `rust/` Cargo workspace (`#![forbid(unsafe_code)]`, `clippy::pedantic`, zero prod `unwrap`/`expect`/`panic`), embedded `Fira Sans` + `DejaVu Sans Mono` fonts (`rust/assets/fonts/LICENSES.txt`), frozen `c989m-core` traits/types, custom dark charcoal + cyan/magenta `theme.rs`, and `widgets/chrome.rs` UI primitives.
- [x] **Wave 1 — `c989m-core` Implementation (`T1.1`–`T1.13`, 3 Parallel Disjoint Specialists):**
  - **1A (`protocol.rs`, `validation.rs`):** Runtime `04 18` / `04 op` / `04 02` / `04 f0` engine, `HidapiTransport` (`0c45:8006` `if00`, RAII `c989mctl.lock`), `MockHidTransport`, `MemoryDevice`, and strict 5-table validators (`SR-1`–`SR-5`).
  - **1B (`codec.rs`, `keymap.rs`, `layout.rs`, `diff.rs`):** Key/lighting/wheel (`0..5`) codecs, 159-slot keymap & 144-slot LED matrix, 5-cluster split ergonomic `1u` geometry + 7 `LightingZone` presets, and semantic `DeviceDiff`.
  - **1C (`profile.rs`, `backup.rs`, `probe.rs`, `diagnostics.rs`):** `100%` `c989mctl`-compatible TOML/JSON profile engine & `~/.config/c989m/profiles/` library, atomic `.bin` backup/restore, 6-color LED tester, and Linux read-only USB/`udev`/HID-BPF diagnostics.
- [x] **Gate 1 — Read-Only Observer Core Audit (`T1.G`):** Zero `unsafe`/prod-panic verification + bidirectional Rust ↔ Python `c989mctl profile validate` parity check.
- [x] **Wave 2 — `c989m-gui` Implementation (`T2.1`–`T2.10`, 3 Parallel Disjoint Specialists):**
  - **2A (`worker.rs`, `state.rs`, `app.rs`, `main.rs`):** Serialized off-thread HID worker, non-blocking `rfd` `xdg-portal` helpers, TEA `UiAction` reducer + 32-step `Ctrl+Z` undo stack, `gui.toml` `skip_apply_confirm`, and deterministic `--demo --screenshot-dir` PNG driver.
  - **2B (`widgets/{mod,keyboard_canvas,smart_wheel,color_picker}.rs`):** Interactive `egui::Painter` split ergonomic keyboard canvas (drag-paint, auto-contrast LED bloom), metallic Smart Wheel dial, and cached `256×256` HSV color wheel.
  - **2C (`views/{mod,profiles,layout,lighting,wheel,probe,system,apply_modal,setup_modal}.rs`):** All 6 inspector tabs plus `Review & Apply` diff modal and native Linux Setup Checklist modal.
- [x] **Gate 2 & Wave 3 — Visual Screenshot Audit, Polish & Release Packaging (`T2.G1`–`T2.G2`, `T3.1`–`T3.3`):** 8-frame `1280×800` PNG visual inspection, `packaging/PKGBUILD-gui`, `packaging/install-user.sh --gui`, `cargo build --release --workspace`, Python test suite pass, and live read-only hardware smoke test.

</details>

---

## Part II — `v1.1` Execution Plan (Firmware Update, `0c45:7040` BootROM Recovery, `--licenses`, Verification-Scaffolding Cleanup & Dependency Audit)

### Global `v1.1` Execution Guardrails (Mandatory for Every Agent)

1. **Zero Unauthorized Host or Hardware Touch:**
   - **NEVER** read/write/modify `/home/sharivegas/.config/hypr/*`.
   - **NEVER** open `/dev/hidraw*` inside unit/integration tests (`cargo test` and `python3 -m unittest` must run `100%` against `MockHidTransport` / `MockIspTransport` / `MemoryDevice` and in-memory synthetic PE32/ZIP/I32HEX fixtures).
   - **NEVER** send unprompted flash or ISP write commands (`04 11`–`04 27`, `04 f0`, `AA 42 89 5A...`, ISP `0x01`–`0x07`) to live hardware; Wave F3's live smoke gate is strictly **read-only** (`04 05` / `bcdDevice` / table reads).
2. **100% Standalone Rust vs. Python Independence:**
   - `c989m-gui` (`c989m-core` + `eframe`) and `c989mctl` (Python 3.11+ stdlib) must never shell out to, import, or depend on each other at build time or runtime.
3. **One-Time Wave F0 Lockfile Pinning → 100% Offline `--locked` Execution:**
   - Only **Wave F0 (`T-F0.1`)** updates `c989m-core/Cargo.toml` and `rust/Cargo.lock` (locking audited pure-Rust `object`, `zip`, `ihex`, and `sha2`). Every subsequent Cargo command in **Waves F1–F3 and Gates F1–F2** MUST pass `--locked`.
4. **Zero Vendor Firmware Blobs in Git:**
   - Never commit or stage `*.exe`, `*.hex`, or proprietary firmware `.bin` images. All required tests synthesize valid/mutated PE32 `.rsrc` + PKZIP + `0x00`-fill I32HEX fixtures in memory, with an optional auto-detected vector check when `C989_FW_Upgrade_V1.82.exe` is present locally (skipping cleanly when absent).

### Disjoint File Ownership Matrix (`v1.1` Waves F0–F3)

| Wave / Role | Agent Handle | Exclusive Owned Files (Zero Overlap Within Parallel Waves) |
| :--- | :--- | :--- |
| **Wave F0** (Serial) | `scaffold-fw` | `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/crates/c989m-core/Cargo.toml`, `udev/70-c989m.rules`, frozen contract stubs in `rust/crates/c989m-core/src/{lib,firmware,protocol,keymap,probe,backup,diagnostics}.rs` & `rust/crates/c989m-gui/src/{state,worker}.rs` (+ minimal `VerificationStatus`/`ProbeGroup` compile-compat touchups in `c989m-gui/src/{views/probe.rs,widgets/keyboard_canvas.rs}`) |
| **Wave F1** (Parallel 1/3) | **Specialist F1-A** | `rust/crates/c989m-core/src/firmware.rs`, `rust/crates/c989m-core/src/protocol.rs` |
| **Wave F1** (Parallel 2/3) | **Specialist F1-B** | `rust/crates/c989m-core/src/keymap.rs`, `rust/crates/c989m-core/src/layout.rs`, `rust/crates/c989m-core/src/probe.rs`, `rust/crates/c989m-core/src/backup.rs`, `rust/crates/c989m-core/src/diagnostics.rs` |
| **Wave F1** (Parallel 3/3) | **Specialist F1-C** | `c989m/firmware.py`, `c989m/protocol.py`, `c989m/keymap.py`, `c989m/probe.py`, `c989m/cli.py`, `tests/test_firmware.py`, `tests/test_keymap.py`, `tests/test_probe.py`, `tests/test_cli.py` |
| **Gate F1** (Read-Only) | `observer-fw-core` | *None — strictly read-only code & cross-language parity audit* |
| **Wave F2** (Parallel 1/2) | **Specialist F2-A** | `rust/crates/c989m-gui/src/main.rs`, `rust/crates/c989m-gui/src/app.rs`, `rust/crates/c989m-gui/src/state.rs`, `rust/crates/c989m-gui/src/worker.rs` |
| **Wave F2** (Parallel 2/2) | **Specialist F2-B** | `rust/crates/c989m-gui/src/views/mod.rs`, `rust/crates/c989m-gui/src/views/system.rs`, `rust/crates/c989m-gui/src/views/firmware_modal.rs`, `rust/crates/c989m-gui/src/views/setup_modal.rs`, `rust/crates/c989m-gui/src/views/probe.rs` |
| **Gate F2** (Read-Only) | `observer-fw-gui` | *None — strictly read-only code, 9-PNG visual audit & post-mortem dependency/`unsafe` audit* |
| **Wave F3** (Serial) | `release-fw` | `README.md`, `docs/screenshots/firmware_modal.png`, `bpf/0010-CloudNine__C989M.bpf.c` *(comment only)*, `packaging/install-user.sh`, `packaging/PKGBUILD`, `packaging/PKGBUILD-gui`, `docs/TASKS.md` *(+ targeted Gate F2 polish fixes if reported)* |

---

## Wave F0 — Dependencies, Frozen Contracts & `udev` Scaffold (`scaffold-fw`)

**Goal:** Lock Option B's audited pure-Rust firmware crates (`object`, `zip`, `ihex`, `sha2`) into `rust/Cargo.lock` once, update `udev/70-c989m.rules` for `0c45:7040` BootROM recovery, and land compiling frozen `v1.1` public contracts (including simplified `SlotInfo` without `VerificationStatus`) so all Wave F1 & F2 specialists run 100% offline with `--locked` and zero signature drift.

- **Owns exclusively:** `rust/Cargo.toml`, `rust/Cargo.lock`, `rust/crates/c989m-core/Cargo.toml`, `udev/70-c989m.rules`, `rust/crates/c989m-core/src/{lib,firmware,protocol,keymap,probe,backup,diagnostics}.rs`, `rust/crates/c989m-gui/src/{state,worker}.rs`, plus minimal `VerificationStatus`/`ProbeGroup` compile-compatibility adjustments in `rust/crates/c989m-gui/src/views/probe.rs` and `rust/crates/c989m-gui/src/widgets/keyboard_canvas.rs`
- **Forbidden:** `c989m/*.py`, `tests/*.py`, `README.md`, `PROTOCOL.md`, `docs/*`, `packaging/*`, `bpf/*`, `/home/sharivegas/.config/hypr/*`, any `/dev/hidraw*` access
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §2–4, §7`, `docs/DESIGN.md §2–3`, `docs/IMPLEMENTATION.md §1.2, §2.1–2.4, §3.3`, `docs/RUST_BLUEPRINT.md §1–3, §6`
- **Done Gate:**
  ```bash
  cd rust && cargo tree --workspace --edges normal,build --locked && cargo fmt --all -- --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo check --workspace --locked
  ```

- [x] **T-F0.1 — Option B Audited Pure-Rust Crates & One-Time `Cargo.lock` Update**
  - Add `object = { version = "0.36", default-features = false, features = ["read_core", "pe"] }`, `zip = { version = "2", default-features = false, features = ["deflate"] }`, `ihex = { version = "3.0", default-features = false }`, and `sha2 = { version = "0.10", default-features = false }` to `rust/crates/c989m-core/Cargo.toml` (and bump workspace version in `rust/Cargo.toml` to `0.2.0`).
  - Run a one-time `cargo fetch` / lockfile resolution updating `rust/Cargo.lock`, and inspect `cargo tree --workspace --edges normal,build --locked` to confirm **zero** OpenSSL, **zero** new C/`-sys` crates (`bzip2-sys`, `zstd-sys`, `libz-sys`, etc.), and **zero** GTK/Qt/WebKit bloat.
- [x] **T-F0.2 — Dual-PID Non-Root `udev` Rule (`udev/70-c989m.rules`)**
  - Update `udev/70-c989m.rules` to tag `ENV{C989M_HIDRAW}="1"` for both runtime `0c45:8006` and cold-boot SONiX `SN32F248B` Mask-ROM ISP `0c45:7040` and apply `TAG+="uaccess"` on `ATTRS{bInterfaceNumber}=="00"`, with a concise single-unit hardware provenance header comment (`0c45:8006` `v1.82` + `SN32F248B` Mask-ROM `0c45:7040`).
- [x] **T-F0.3 — Frozen `v1.1` Public Contracts & `VerificationStatus` Removal Skeleton**
  - Remove `VerificationStatus` from `c989m-core/src/{lib,keymap,probe}.rs`, simplifying `SlotInfo` to `(slot, name, row, col, section, aliases)` and `ProbeGroup` to the 12 physical groups (`Macros`, `Nav`, `Numpad`, `Bottom`, `Row0`..`Row6`, `All`; updating the 2 `#[cfg(test)]` references in `c989m-gui/src/{views/probe.rs,widgets/keyboard_canvas.rs}`).
  - Land compiling public type/trait contracts in `c989m-core/src/{lib,firmware,protocol,backup,diagnostics}.rs` (`DeviceMode`, `BcdVersion`, `DeviceInfoReport`, `OP_READ_DEVICE_INFO`, `PID_SONIX_BOOTROM`, `FirmwareContainerFormat`, `FirmwareInspection`, `FirmwarePhase`, `FirmwareUpdateOpts`, `FirmwareUpdateReport`, `FirmwareError`, `IspTransport`, `MockIspTransport`, `UsbPresence`, `write_atomic_fw_backup`) and `c989m-gui/src/{state,worker}.rs` (`ConnectionMode::BootRomRecovery`, `FirmwareInfo`, `StagedFirmwarePackage`, `FirmwareFlashState`, `DialogResult`, `WorkerCmd`, `WorkerEvent`, `AppEffect`, `UiAction` firmware & license variants).
  - Pre-warm and verify zero warnings with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo check --workspace --locked` (exit `0`).

---

## Wave F1 — Core & Standalone Python Implementation (3 Parallel Disjoint Specialists)

### Specialist F1-A: Rust Firmware Container Loader, `04 05` Version Reader & `SN32F248B` ISP Engine
- **Owns exclusively:** `rust/crates/c989m-core/src/firmware.rs`, `rust/crates/c989m-core/src/protocol.rs`
- **Forbidden:** `Cargo.toml`, `Cargo.lock`, `lib.rs`, any other `.rs` file (`keymap.rs`, `layout.rs`, `probe.rs`, `backup.rs`, `diagnostics.rs`, `validation.rs`, `codec.rs`, `diff.rs`, `profile.rs`, `c989m-gui/*`), any Python/udev/packaging/doc files, `/home/sharivegas/.config/hypr/*`, any live `/dev/hidraw*` access in tests
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §1, §3 (FR-1, FR-10.1, FR-11), §4 (SR-1..SR-2, SR-5, SR-7..SR-11), §7.4–7.7`, `docs/DESIGN.md §2.1–2.4, §5`, `docs/IMPLEMENTATION.md §1.2, §2.1–2.2, §4`, `docs/RUST_BLUEPRINT.md §1–2, §4`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-core --all-targets --locked -- -D warnings && cargo test -p c989m-core --locked firmware:: protocol::
  ```
- [x] **T-F1.1 — Audited Crate Firmware Ingestion, `0x00` Gap Fill & `SR-7` Validator (`firmware.rs`)**
  - Implement in-memory `.exe` (`object::read::pe` `.rsrc` `RT_RCDATA/4012 == 0x00` unencrypted guard + `RT_RCDATA/4011` slice → `zip::ZipArchive` bounded `4 MiB` DEFLATE + CRC-32 extraction of UTF-16LE `Settings\UISettings.ini` + `[SpecialPID*]` `FWName` / `Settings\FWFiles\SN32F240B_32.hex`), standalone `.hex` (`ihex::Reader` applied onto a **`0x00`-prefilled** `[0u8; 65_536]` buffer), and raw `65,536 B` `.bin` ingestion.
  - Implement `halfword_checksum16` (16-bit LE halfword wrapping sum, `0x7855` for `v1.82`), `sha2::Sha256` hex digest, and all 6 `SR-7` structural/authenticity checks (exact `65,536 B`, ARMv6-M `Initial_SP` & odd Thumb `Reset_Handler`, embedded `0c45:8006`/`0c45:8009` USB Device Descriptor + `0x9000` BCD version cross-check, embedded `AA 42 89 5A FF 71 62 CC` Enter-ISP magic, 6 factory `0xaa 0x55` config tails at `0x90BE`, `0x933E`, `0x97BE` *(end of `0x9340..0x97BF` lighting region verified on `v1.82`)*, `0xA3FE`, `0xA43E`, `0xA6BE` unless `allow_custom_firmware`, and `CS1` `55 55 AA AA` footer at `0xFFFC..0xFFFF`).
- [x] **T-F1.2 — `04 05` Device Info, Dual-PID `0c45:7040` Discovery & Transaction-Spanning `HidLockGuard` (`protocol.rs`)**
  - Implement `OP_READ_DEVICE_INFO` (`0x05`, `2` chunks = `128 B` @ `0x9000` with `04 02` byte-sum verification and `40 30 00 00` header validation) + USB `bcdDevice` cross-check/fallback (`hidapi::DeviceInfo::release_number()`), updating `MockHidTransport` to serve `04 05` (`v1.82`).
  - Extend `HidapiTransport` discovery to detect both runtime `0c45:8006` (`if00`) and cold-boot Mask-ROM `0c45:7040` (`if00`, `DeviceMode::BootRomRecovery`, blocking runtime `04 18` table calls when in BootROM mode).
  - Support `C989M_LOCK_HELD=1` and `HidapiTransport::with_held_lock` so an outer `HidLockGuard` spans pre-flash backup → ISP flash → USB reboot → post-flash 5-table restore without dropping `flock` or deadlocking (`SR-11`).
- [x] **T-F1.3 — `SonixIspDevice`, 10-Stage Update/Recovery Pipeline & `MockIspTransport` (`firmware.rs`)**
  - Implement `SonixIspDevice` + the 10-stage pipeline (`SR-8`..`SR-11`): `SR-9` atomic 5-table backup before `AA 42 89 5A FF 71 62 CC`, hot in-place `bx 0x1FFF0301` continuation on `if00` (with fallback `0c45:7040` reopen if dropped) + cold `0c45:7040` direct entry, `0x01` (`0xFAFAFAFA`, Chip ID `0x00000320`, `sec != 0xAA55`, `CodeOption[15:0]` capture), `0x03` (`CodeOption` + `0x5A5A`, `SET_REPORT` only), `0x05` (`start=0`, `count=0x0400`), `1,024 × 64 B` raw pages (`>= 8 ms` pacing + progress callback), completion `GET_REPORT` halfword checksum gate (**withholding `0x07` on mismatch so the MCU stays in BootROM per `SR-10`**), and `0x07` reboot + `0c45:8006` poll + version check + 5-table validated restore.
  - Implement wire-accurate `MockIspTransport` with injectable faults (`wrong_chip_id`, `locked_security_aa55`, `erase_nack`, `fail_at_chunk`, `corrupt_completion_checksum`, `reenum_timeout`).
- [x] **T-F1.4 — Single-Unit Hardware Comments & Offline Unit Tests (`firmware.rs`, `protocol.rs`)**
  - Add concise single-unit hardware provenance comments (`0c45:8006`, `v1.82.0.0`, *YMMV*) on protocol/flash/ISP constants.
  - Write synthetic in-memory PE32 `.rsrc` + DEFLATE ZIP + I32HEX tests (`0x00` vs `0xFF` checksum trap, all 6 `SR-7` mutations, hot `8006` & cold `7040` ISP flows, pre-`0x07` hold-in-BootROM & retry, 5-table preservation vs `factory_defaults`) plus an auto-detected optional local `C989_FW_Upgrade_V1.82.exe` vector test (`0x7855`, SHA-256 `f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d`).

### Specialist F1-B: Rust Clean Matrix, LED Hardware Tester, Atomic `fsync` Backup & `0c45:7040` Diagnostics
- **Owns exclusively:** `rust/crates/c989m-core/src/keymap.rs`, `rust/crates/c989m-core/src/layout.rs`, `rust/crates/c989m-core/src/probe.rs`, `rust/crates/c989m-core/src/backup.rs`, `rust/crates/c989m-core/src/diagnostics.rs`
- **Forbidden:** `Cargo.toml`, `Cargo.lock`, `lib.rs`, `firmware.rs`, `protocol.rs`, `validation.rs`, `codec.rs`, `diff.rs`, `profile.rs`, `c989m-gui/*`, any Python/udev/packaging/doc files, `/home/sharivegas/.config/hypr/*`, live `/dev/hidraw*` writes or `sudo` calls
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §1, §3 (FR-2.4, FR-7..FR-9, FR-11.3), §4 (SR-6, SR-9), §7.7`, `docs/DESIGN.md §2.1–2.2, §4`, `docs/IMPLEMENTATION.md §2.3–2.4, §4`, `docs/RUST_BLUEPRINT.md §1–2, §4`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-core --all-targets --locked -- -D warnings && cargo test -p c989m-core --locked keymap:: layout:: probe:: backup:: diagnostics::
  ```
- [x] **T-F1.5 — Strip `VerificationStatus` Scaffolding & Add Single-Unit Hardware Comments (`keymap.rs`, `layout.rs`, `probe.rs`)**
  - Cleanly strip all remaining `VerificationStatus`, `keymap_status`, `led_status`, `keymap_note`, `led_note`, `ProbeGroup::{Uncertain, Inferred}`, `ProbeEntry::{status, note}`, and `only_inferred` scaffolding from `keymap.rs` and `probe.rs` so `SlotInfo` is purely `(slot, name, row, col, section, aliases)` across the 114 physical keys and `probe.rs` is cleanly the 12-group **6-Color LED Hardware Tester**.
  - Add concise single-unit hardware provenance comments (`0c45:8006`, `v1.82.0.0`, *YMMV*) on the 18-column matrix constants, non-obvious slot coordinates (`KP_7..KP_9`, `BACKSLASH`, `ENTER`, `LEFT..RIGHT`), and physical split geometry tables in `keymap.rs` and `layout.rs`.
- [x] **T-F1.6 — Durable `fsync` Pre-Flash 5-Table Backup Writer (`backup.rs`, `SR-9`)**
  - Implement `backup::write_atomic_fw_backup` (and XDG `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<YYYYMMDD-HHMMSS>/` timestamped snapshot discovery helper): validate all 5 runtime tables (`SR-3`), write each via sibling temporary file + `File::sync_all()` + atomic `fs::rename`, and `sync_all()` the backup directory on Unix so all 5 `.bin` files and directory entries are durable before ISP entry.
- [x] **T-F1.7 — Dual-PID `UsbPresence` & `0c45:7040` `udev` Rule Diagnostics (`diagnostics.rs`)**
  - Implement `UsbPresence` (`Runtime8006`, `BootRom7040`, `Missing`) on `HostDiagnostics`, detect cold-boot `0c45:7040` enumeration (`CheckStatus::Warning` guiding the user to `System → Firmware Update & Recovery`, with HID-BPF marked `CheckStatus::NotApplicable`), inspect `/etc/udev/rules.d/70-c989m.rules` to warn if an older `v1.0` rule lacks `0c45:7040`, update `UDEV_FIX_CMD` to match `udev/70-c989m.rules`, and add unit tests covering `8006`, `7040`, missing `7040` udev coverage, and `Missing` states.

### Specialist F1-C: Standalone Python Stdlib Firmware Suite & Matrix Cleanup (`c989mctl`)
- **Owns exclusively:** `c989m/firmware.py`, `c989m/protocol.py`, `c989m/keymap.py`, `c989m/probe.py`, `c989m/cli.py`, `tests/test_firmware.py`, `tests/test_keymap.py`, `tests/test_probe.py`, `tests/test_cli.py`
- **Forbidden:** `rust/*`, `udev/*`, `bpf/*`, `packaging/*`, `docs/*`, `README.md`, `PROTOCOL.md`, external PyPI dependencies, subprocess calls to `c989m-gui`/`wine`/`7z`/`wrestool`, `/home/sharivegas/.config/hypr/*`, live `/dev/hidraw*` access in automated tests
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §1–2, §3 (FR-8, FR-11), §4 (SR-1..SR-11), §7.4–7.7`, `docs/DESIGN.md §2.2, §2.4, §3.5`, `docs/IMPLEMENTATION.md §1.1–1.2, §2.1–2.3, §3.1, §4`
- **Done Gate:**
  ```bash
  python3 -m unittest discover -s tests -v && python3 -B ./c989mctl keys --kind both >/dev/null && python3 -B ./c989mctl probe plan --group numpad >/dev/null && python3 -B ./c989mctl firmware --help >/dev/null
  ```
- [x] **T-F1.8 — 100% Stdlib Firmware Loader, `04 05` Reader & `SN32F248B` ISP Engine (`c989m/firmware.py`, `c989m/protocol.py`)**
  - Extend `c989m/protocol.py` with `OP_READ_DEVICE_INFO` (`0x05`, `2` chunks = `128 B`) + Linux sysfs `bcdDevice` fallback, dual-PID `0c45:8006` / `0c45:7040` (`if00`) discovery, and re-entrant transaction-spanning `hid_lock` (`C989M_LOCK_HELD=1`, `SR-11`).
  - Author pure Python 3.11+ stdlib `c989m/firmware.py`: bounds-checked PE32 `.rsrc` (`RT_RCDATA/4012 == 0x00` + `RT_RCDATA/4011`) → `zipfile.ZipFile(io.BytesIO(...))` (`4 MiB` cap + CRC-32 check) → UTF-16LE `UISettings.ini` + `0x00`-prefilled 64 KiB I32HEX/BIN decoder, `hashlib.sha256`, `halfword_checksum16` (`0x7855`), `SR-7`..`SR-11` validators, `fsync` 5-table backup writer (`~/.local/state/c989m/fw-backups/<YYYYMMDD-HHMMSS>/`), 6-step `SN32F248B` ISP state machine (with pre-`0x07` checksum mismatch hold-in-BootROM), `DeferSignals(SIGINT, SIGTERM)` across erase-to-verify, and wire-accurate `MockIspDevice`.
- [x] **T-F1.9 — CLI Firmware Subcommands & `status` Integration (`c989m/cli.py`, `c989m/firmware.py`)**
  - Update `c989mctl status` to print `Firmware: 1.82 (BCD 0x0182)` in runtime mode or report `SONiX SN32F248B Mask-ROM ISP Recovery Mode (0c45:7040)` with recovery command guidance when attached in BootROM mode.
  - Register `c989mctl firmware {version,inspect,update}` (`version [--json]`, offline `inspect <FILE> [--allow-custom-firmware] [--json]`, and `update <FILE> [--dry-run] [--factory-defaults] [--restore-from DIR] [--allow-custom-firmware] [--yes]`).
- [x] **T-F1.10 — Strip `verified`/`inferred` Scaffolding, Add Single-Unit Comments & Unit Tests (`c989m/{keymap,probe,cli}.py`, `tests/`)**
  - Simplify `SlotInfo` in `c989m/keymap.py` to `(slot, name, row, col, section, aliases)` (removing `VALID_STATUSES`, `status`, `note`, `KEYMAP_SLOT_STATUS`, `LED_SLOT_STATUS`, and `keys --status`), and simplify `c989m/probe.py` to the 12 physical LED Tester groups (removing `"uncertain"`, `"inferred"`, and `--only-inferred`, defaulting `--group` to `"numpad"`).
  - Add concise single-unit hardware provenance comments (`0c45:8006`, `v1.82.0.0`, *YMMV*) across `c989m/{protocol,firmware,keymap}.py`, update `tests/test_{keymap,probe,cli}.py`, and author comprehensive `tests/test_firmware.py` (synthetic PE32/ZIP/HEX `0x00` vs `0xFF` trap, `SR-7`..`SR-11` gates, hot `8006` + cold `7040` + hold-in-BootROM flows, `--dry-run`, and auto-detected optional local `C989_FW_Upgrade_V1.82.exe` check).

---

## Gate F1 — Read-Only Observer Audit (`observer-fw-core`)

- **Role:** Fresh read-only Observer auditing `c989m-core` and standalone Python `c989m/` parity before GUI integration begins.
- **Owns exclusively:** *None (strictly read-only; edits zero files)*
- **Forbidden:** Editing any file in the workspace, opening `/dev/hidraw*`, touching `/home/sharivegas/.config/hypr/*`
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §2–5, §7`, `docs/DESIGN.md §2`, `docs/IMPLEMENTATION.md §1–2, §3.1, §4`, `docs/RUST_BLUEPRINT.md §1–4, §6`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test -p c989m-core --locked && cd .. && python3 -m unittest discover -s tests -v && ! grep -rnE "VerificationStatus|keymap_status|led_status|keymap_note|led_note|VALID_STATUSES|--only-inferred" rust/crates/ c989m/ tests/
  ```

- [x] **T-F1.G — Core & Cross-Language Firmware Parity Audit**
  - Verify `c989mctl firmware inspect --json` and `c989m_core::firmware::inspect_firmware_bytes` produce identical `bcd_version`, `sha256`, `halfword_checksum16` (`0x7855` on `v1.82` / identical digest on synthetic PE32 fixture), and `SR-7` error rejection.
  - Verify explicit tests exist and pass in **both** Rust and Python for: `0x00` vs `0xFF` gap-fill (`0x7855` vs `0x6B87`), all 6 `SR-7` checks, `SR-8` wrong Chip ID (`!= 0x0320`) & `sec == 0xAA55` pre-erase abort, `SR-9` `fsync` 5-table backup before `AA 42 89 5A...`, `SR-10` pre-`0x07` checksum mismatch hold-in-BootROM (verifying `0x07` is **never** sent on mismatch), and `SR-11` transaction-spanning `c989mctl.lock`.
  - Confirm zero `VerificationStatus` / `--status` leftovers, zero cross-stack subprocess/import coupling (`c989m-gui` ↔ `c989mctl`), zero `unsafe`, and zero production `.unwrap()` / `.expect()` / `panic!()`.

---

## Wave F2 — `c989m-gui` Firmware UX, BootROM Recovery & `--licenses` (2 Parallel Disjoint Specialists)

### Specialist F2-A: GUI CLI (`--licenses`), App Shell Lock (`SR-11`), Worker & 9-Frame Screenshot Driver
- **Owns exclusively:** `rust/crates/c989m-gui/src/main.rs`, `rust/crates/c989m-gui/src/app.rs`, `rust/crates/c989m-gui/src/state.rs`, `rust/crates/c989m-gui/src/worker.rs`
- **Forbidden:** `Cargo.toml`, `Cargo.lock`, `c989m-core/*`, `theme.rs`, `widgets/*`, `views/*`, any Python/packaging/doc files, blocking I/O on the `egui` UI thread, `/home/sharivegas/.config/hypr/*`, live `/dev/hidraw*` access in tests
- **Refs:** `docs/REQUIREMENTS.md §3 (FR-1, FR-10.1, FR-11.5), §4 (SR-10, SR-11), §5 (NFR-2, NFR-3)`, `docs/DESIGN.md §1, §3.2–3.4, §5`, `docs/IMPLEMENTATION.md §3.2–3.4`, `docs/RUST_BLUEPRINT.md §1–3, §5`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-gui --all-targets --locked -- -D warnings && cargo test -p c989m-gui --locked state:: worker:: && cargo run -p c989m-gui --locked -- --licenses >/dev/null
  ```
- [x] **T-F2.1 — Self-Contained `--licenses` CLI Flag (`main.rs`, `state.rs`)**
  - Embed `EMBEDDED_MIT_LICENSE` (`include_str!("../../../../LICENSE")`) and `EMBEDDED_FONT_LICENSES` (`include_str!("../../../assets/fonts/LICENSES.txt")`) into the binary.
  - Handle `-L` / `--licenses` in `main.rs` (and document in `--help`), printing both full license texts cleanly to stdout and returning `ExitCode::SUCCESS` (`0`) without opening a Wayland/X11 window (satisfying `SIL OFL-1.1` Condition 2 for single-binary distribution).
- [x] **T-F2.2 — Firmware Worker Commands, `BootRomRecovery` State & Safe Demo Simulation (`worker.rs`, `state.rs`)**
  - Query live `FirmwareInfo` (`04 05` + `bcdDevice`) on runtime `0c45:8006` connect (`Some(v1.82)` in `Demo`), and transition cleanly to `ConnectionMode::BootRomRecovery` (auto-selecting `NavTab::System` and disabling routine runtime `Apply`) when `0c45:7040` is discovered.
  - Implement non-blocking `rfd` portal helpers for `DialogResult::FirmwareFile` (`*.exe`, `*.hex`, `*.bin`) and `DialogResult::FirmwareRestoreDir`, plus `WorkerCmd::{InspectFirmware, StartFirmwareUpdate, RetryBootRomFlash}` emitting per-phase / per-page (`1..=1,024`) `WorkerEvent::FirmwarePhaseProgress`, `FirmwareHeldInBootRom`, and `FirmwareCompleted` (running safely against `MockIspTransport` + `MemoryDevice` when in `ConnectionMode::Demo`).
  - Maintain exhaustive `match` discipline across all `UiAction`, `AppEffect`, `WorkerCmd`, and `WorkerEvent` arms, ensuring `GuiPrefs::skip_apply_confirm` **never** bypasses `FirmwareFlashState::Confirming`.
- [x] **T-F2.3 — `SR-11` Window/UI Lock, 9-Frame Screenshot Driver & Headless Tests (`app.rs`, `state.rs`, `worker.rs`)**
  - Enforce `SR-11` in `app.rs` while `FirmwareFlashState::Running`: cancel window close (`ViewportCommand::CancelClose` with inline toast/notice), lock nav rail tab switching, disable top-bar `Apply`/`Discard` and `Ctrl+Z`/`Esc`, and render the top-bar status pill (`Connected · v1.82` vs amber `BootROM Recovery · 0c45:7040`).
  - Extend `ScreenshotDriver` from 8 to **9 deterministic `1280×800` frames**, adding `firmware_modal.png` (pre-populated verified `v1.82` / `0x7855` `StagedFirmwarePackage` in `FirmwareFlashState::Confirming`), and add headless state/worker unit tests covering offline inspection, Demo ISP simulation, `BootRomRecovery`, and `HeldInBootRom` retry.

### Specialist F2-B: System Firmware Card, Non-Skippable Flash Modal, License Viewer & Setup Modal
- **Owns exclusively:** `rust/crates/c989m-gui/src/views/mod.rs`, `rust/crates/c989m-gui/src/views/system.rs`, `rust/crates/c989m-gui/src/views/firmware_modal.rs`, `rust/crates/c989m-gui/src/views/setup_modal.rs`, `rust/crates/c989m-gui/src/views/probe.rs`
- **Forbidden:** `Cargo.toml`, `Cargo.lock`, `c989m-core/*`, `main.rs`, `app.rs`, `state.rs`, `worker.rs`, `theme.rs`, `widgets/*`, `views/{profiles,layout,lighting,wheel,apply_modal}.rs`, direct HID calls, blocking `rfd` calls on UI thread, raw Unicode emoji chrome, `/home/sharivegas/.config/hypr/*`
- **Refs:** `docs/REQUIREMENTS.md §3 (FR-8..FR-11), §4 (SR-6..SR-11), §5 (NFR-1)`, `docs/DESIGN.md §3.1–3.4, §5`, `docs/IMPLEMENTATION.md §2.4, §3.3–3.4`, `docs/RUST_BLUEPRINT.md §1–3, §5`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-gui --all-targets --locked -- -D warnings && cargo test -p c989m-gui --locked
  ```
- [x] **T-F2.4 — System View: Live Firmware Identity, Firmware Update & Recovery Card, and License Viewer (`views/system.rs`)**
  - Update **Device Identity & Connection** to display `SONiX SN32F248B`, dynamic USB identity (`0c45:8006 (if00)` or amber `BootROM Recovery Mode (0c45:7040)` banner), and live **Firmware Version** (`v1.82 · SN32F248B` or `Unprogrammed / Mask-ROM Bootloader`).
  - Build the **Firmware Update & Recovery** card using `widgets/chrome.rs` primitives: **[Select Firmware File…]** + **[Clear]**, pre-flight `SR-7` inspection summary badge (`Verified C989M Firmware` vs `Blocked · Invalid Image`), container source, MCU, embedded BCD version, `0x7855`-style halfword checksum, SHA-256 prefix, `☑ Preserve keymaps, lighting & Smart Wheel` toggle (default ON in `Live`/`Demo`) or optional **[Restore Backup Folder After Recovery…]** picker in `BootRomRecovery`, and primary **[Update Firmware…]** / **[Recover Keyboard Firmware…]** / **[Simulate Firmware Update…]** CTA.
  - Add **[View MIT & Font Licenses]** in **About** opening a clean scrollable monospace license viewer modal (`Copy All` + `Close`).
- [x] **T-F2.5 — Dedicated Non-Skippable Firmware Flash Confirmation & 1,024-Page Progress Modal (`views/firmware_modal.rs`, `views/mod.rs`)**
  - Implement `views/firmware_modal.rs` (pure `&AppState -> Vec<UiAction>`):
    - **Confirming state:** Current device mode/version, verified target image metadata (`v1.82`, `0x7855`, SHA-256), pre-flash backup destination (`~/.local/state/c989m/fw-backups/<timestamp>/`), config preservation summary, prominent *"Do not unplug the keyboard during firmware programming (~10s)"* warning (or cyan `Demo Simulation — Zero Hardware I/O` banner in Demo Mode), **[Cancel]**, and **[Confirm & Flash Firmware]**.
    - **Running state (`SR-11`):** Non-dismissible 6-step milestone checklist, smooth `page / 1,024` progress bar, and elapsed timer.
    - **Held-in-BootROM (`SR-10`) & Completed states:** Clear checksum-mismatch hold explanation with one-click **[Retry Flash in BootROM]**, and completion summary with preserved backup path.
- [x] **T-F2.6 — `0c45:7040` Setup Checklist Card & Clean 6-Color LED Tester View (`views/setup_modal.rs`, `views/probe.rs`)**
  - Update `views/setup_modal.rs` to render `UsbPresence::BootRom7040` status clearly and surface the dual-PID (`0c45:8006` + `0c45:7040`) `udev/70-c989m.rules` check & one-click copyable fix command.
  - Ensure `views/probe.rs` presents a clean, crisp 12-group **6-Color LED Hardware Tester** with zero `VerificationStatus` / `Uncertain` / `Inferred` leftovers.

---

## Gate F2 — Read-Only Observer Code + 9-Screenshot Visual Audit & Post-Mortem Dependency/`unsafe` Audit (`observer-fw-gui`)

- **Role:** Fresh read-only Observer auditing `c989m-gui` code, inspecting all 9 rendered `1280×800` PNG frames via `read_file`, and executing the Post-Mortem Crate Dependency & `unsafe` Surface Audit.
- **Owns exclusively:** *None (strictly read-only; writes temporary screenshots only to `<scratch>/screenshots-v1.1`)*
- **Forbidden:** Editing any workspace file, opening `/dev/hidraw*`, touching `/home/sharivegas/.config/hypr/*`
- **Refs:** `docs/REQUIREMENTS.md`, `docs/DESIGN.md §3–5`, `docs/IMPLEMENTATION.md §1.2, §3–4`, `docs/RUST_BLUEPRINT.md §1–6`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked && cargo tree --workspace --edges normal,build --locked && cargo run -p c989m-gui --locked -- --licenses >/dev/null && cargo run -p c989m-gui --locked -- --demo --screenshot-dir /tmp/c989m-v11-audit-shots
  ```

- [x] **T-F2.G1 — Static, TEA Architecture & Safety Guardrail Audit**
  - Verify `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, and `c989m-gui --licenses` all exit `0`.
  - Confirm pure action-returning views (`&AppState -> Vec<UiAction>`), exhaustive `match` arms (zero `_ => {}` on internal enums), non-blocking `rfd` file dialogs, `SR-11` close/navigation locks during `FirmwareFlashState::Running`, and `skip_apply_confirm` never bypassing `firmware_modal`.
- [x] **T-F2.G2 — 9-PNG `1280×800` Visual Screenshot Inspection**
  - Capture and visually inspect all **9** PNGs (`profiles.png`, `layout.png`, `lighting.png`, `wheel.png`, `probe.png`, `system.png`, `apply_modal.png`, `firmware_modal.png`, `setup_modal.png`) via `read_file`: verify typography contrast, card/modal alignment, unclipped buttons/badges, clean `LED Tester` layout in `probe.png`, complete `Firmware Update & Recovery` card in `system.png`, and crisp `Firmware Flash Confirmation` layout in `firmware_modal.png`.
- [x] **T-F2.G3 — Post-Mortem Crate Dependency Tree & `unsafe` Surface Audit**
  - Inspect `cargo tree --workspace --edges normal,build --locked` end-to-end: catalog every newly introduced direct and transitive crate from `object` (`read_core`, `pe`), `zip` (`deflate`), `ihex`, and `sha2`; verify permissive open-source license compatibility (`MIT` / `Apache-2.0` / `Zlib` / `BSD` / `MPL-2.0` / `Unicode-3.0`); confirm **zero** OpenSSL, **zero** new C/`-sys` libraries, and **zero** GTK/Qt/WebKit dependencies.
  - Verify `#![forbid(unsafe_code)]` is active at both crate roots (`c989m-core/src/lib.rs`, `c989m-gui/src/main.rs`) and confirm all FFI `unsafe` remains strictly encapsulated inside the documented host boundaries (`hidapi-hidraw` and `eframe`/`wayland-client`/`xkbcommon`/`glow`).

---

## Wave F3 — Packaging, Docs, Release Build & Read-Only Live `04 05` Smoke Gate (`release-fw`)

- **Owns exclusively:** `README.md`, `docs/screenshots/firmware_modal.png`, `bpf/0010-CloudNine__C989M.bpf.c` *(provenance header comment only)*, `packaging/install-user.sh`, `packaging/PKGBUILD`, `packaging/PKGBUILD-gui`, `docs/TASKS.md` *(plus any targeted polish fixes flagged by Gate F2)*
- **Forbidden:** Any unprompted flash or ISP writes on `/dev/hidraw*` (`04 11`–`04 27`, `04 f0`, `AA 42 89 5A...`, ISP `0x01`–`0x07`), `/home/sharivegas/.config/hypr/*`, `sudo`/`pkexec` execution
- **Refs:** `PROTOCOL.md`, `docs/REQUIREMENTS.md §1, §3 (FR-11), §4–7`, `docs/IMPLEMENTATION.md §2.3–2.4, §3.1–3.2, §4`, `docs/RUST_BLUEPRINT.md §6`
- **Done Gate:**
  ```bash
  cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked && cargo build --release --workspace --locked && ./target/release/c989m-gui --licenses >/dev/null && cd .. && python3 -m unittest discover -s tests -v && ./c989mctl status && ./c989mctl firmware version
  ```

- [x] **T-F3.1 — Gate F2 Polish Resolution & Hardware-Provenance Comment Sweep**
  - Resolve any visual or code findings from Gate F2 (re-capturing the 9 PNGs to confirm if UI layout changed).
  - Add a concise single-unit hardware provenance comment (`0c45:8006`, firmware `1.82.0.0`, *Works On My Machine / YMMV*) to `bpf/0010-CloudNine__C989M.bpf.c` and verify provenance comments are present across `protocol`, `firmware`, `keymap`, `layout`, `bpf/`, and `udev/`.
- [x] **T-F3.2 — User Documentation & Packaging Updates (`README.md`, `packaging/*`)**
  - Update `README.md` to document `c989mctl firmware {version,inspect,update}`, `c989m-gui` **System → Firmware Update & Recovery** + `0c45:7040` BootROM recovery + `c989m-gui --licenses`, the dual-PID `udev/70-c989m.rules` rule, simplified `c989mctl keys` / `probe` LED Tester flags, and the **Single-Unit Hardware Notice (*Works On My Machine / YMMV*)**.
  - Update `packaging/install-user.sh` to check for `0c45:7040` coverage in `/etc/udev/rules.d/70-c989m.rules` and print non-root reload guidance when outdated; bump `packaging/PKGBUILD` and `packaging/PKGBUILD-gui` to `0.2.0` (preserving `--locked` offline builds and installing updated `udev/70-c989m.rules`).
- [x] **T-F3.3 — Full Release Build & Live Read-Only `04 05` Hardware Smoke Gate**
  - Run `cd rust && cargo build --release --workspace --locked`, verify `./rust/target/release/c989m-gui --licenses`, and run the full Python suite (`python3 -m unittest discover -s tests -v`).
  - Execute a strictly **read-only** live smoke check on the connected Cloud Nine C989M: `./c989mctl status` and `./c989mctl firmware version` confirming live `04 05` Device Info + USB `bcdDevice` report `1.82` (`0x0182`) cleanly without root and with **zero unprompted flash writes**.
