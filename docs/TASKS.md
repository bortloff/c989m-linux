# Cloud Nine C989M GUI — Execution Tasks

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → [DESIGN.md](DESIGN.md) → [IMPLEMENTATION.md](IMPLEMENTATION.md) → [RUST_BLUEPRINT.md](RUST_BLUEPRINT.md) → **TASKS.md**
- **Execution Model:** Hybrid Contract-First + Shared UI Kit + Dual Observer Audit Gates (3–4 cohesive workers per wave, strictly disjoint file ownership, zero merge conflicts by construction).
- **Status:** Ready to Execute

---

## Wave 0 — Workspace Scaffold, Contracts & Pre-Warmed Build (Coordinator Only)

**Goal:** Establish a green, lint-clean Cargo workspace with frozen public type/trait contracts, embedded fonts, shared UI primitives, and pre-compiled upstream crates before any parallel worker launches.
- **Refs:** `REQUIREMENTS.md §2, §4–5`, `DESIGN.md §1, §2.1, §3.1–3.2`, `IMPLEMENTATION.md §1, §2.1`, `RUST_BLUEPRINT.md §1–3, §5–6`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo check --workspace` (exit `0`)

- [ ] **T0.1 — MIT License & Repo Hygiene**
  - Files: `LICENSE`, `.gitignore` (add `rust/target/`)
  - Add standard MIT license header & `LICENSE` file at repo root.
- [ ] **T0.2 — Cargo Workspace & Assets**
  - Files: `rust/Cargo.toml`, `rust/crates/c989m-core/Cargo.toml`, `rust/crates/c989m-gui/Cargo.toml`, `rust/assets/fonts/*` (copy OFL `FiraSans-Regular.ttf`, `FiraSans-SemiBold.ttf`, `DejaVuSansMono.ttf` + `LICENSES.txt`), `rust/assets/c989m.desktop`
  - Configure workspace lints (`#![forbid(unsafe_code)]`, `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]`, `clippy::pedantic`).
- [ ] **T0.3 — Frozen `c989m-core` Public Contracts**
  - Files: `rust/crates/c989m-core/src/lib.rs`, plus compiling contract stubs for `protocol.rs`, `validation.rs`, `codec.rs`, `keymap.rs`, `layout.rs`, `diff.rs`, `profile.rs`, `backup.rs`, `probe.rs`, `diagnostics.rs`
  - Lock exact domain types (`TableId`, `TableSpec`, `DeviceTables`, `DeviceTransport`, `Rgb`, `Brightness`, `Speed`, `KeySlot`, `LedSlot`, `KeyBinding`, `LightMode`, `LightRecord`, `WheelFunc`, `WheelSlot`, `ValidationResult`, `TableDiff`, `DeviceDiff`, `CoreError`).
- [ ] **T0.4 — Frozen `c989m-gui` Theme, Shared UI Kit & Action Contract**
  - Files: `rust/crates/c989m-gui/src/theme.rs`, `rust/crates/c989m-gui/src/widgets/chrome.rs`, `rust/crates/c989m-gui/src/state.rs` (contract types: `NavTab`, `KeyLayer`, `UiAction`, `AppState` skeleton), `rust/crates/c989m-gui/src/main.rs` (stub)
  - Implement custom dark charcoal + cyan/magenta `Visuals`, embedded fonts, geometric vector icons, and shared UI primitives (`section_card`, `pill_button`, `segmented_toggle`, `status_badge`, `step_bar`) so every Wave 2 view shares one cohesive design language.
- [ ] **T0.5 — Wave 0 Pre-Warm Gate**
  - Run `cargo check --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` (compiles all upstream deps once; must exit `0`).

---

## Wave 1 — `c989m-core` Implementation (3 Parallel Specialists, Disjoint Files)

### Specialist 1A: Protocol, Transport & Validation Engineer
- **Owns exclusively:** `rust/crates/c989m-core/src/protocol.rs`, `rust/crates/c989m-core/src/validation.rs`
- **Forbidden:** `Cargo.toml`, `lib.rs`, any other `.rs` file, any Python files, any live `/dev/hidraw*` access in tests
- **Refs:** `PROTOCOL.md`, `REQUIREMENTS.md §4 (SR-1..SR-6)`, `DESIGN.md §2.3`, `IMPLEMENTATION.md §2.1–2.2`, `RUST_BLUEPRINT.md §1–2, §4`, Python parity reference `c989m/protocol.py` & `c989m/restore.py`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-core --all-targets -- -D warnings && cargo test -p c989m-core protocol:: validation::`
- [ ] **T1.1 — Wire Protocol & Transports (`protocol.rs`)**
  - Implement `TableId`, `TableSpec`, `TABLES`, `checksum16`, `DeviceTables` (with bundled baseline demo tables from `../../../../backups/*.bin`).
  - Implement `DeviceTransport` trait, `SonixDevice<T>` (exact `04 18` + `ff` retry, `04 op`, chunk pacing, `04 02` checksum gate aborting before `04 f0`, `04 f0` commit, optional read-back verify).
  - Implement `HidapiTransport` (`VID 0x0C45`, `PID 0x8006`, `if00`, 65-byte leading-`0x00` feature reports, 20 ms pacing, RAII `Drop` `flock` guard on `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock`).
  - Implement wire-accurate `MockHidTransport` (supports stale-session `ff`, NACK injection, checksum corruption injection) + `MemoryDevice`.
- [ ] **T1.2 — Strict 5-Table Validators (`validation.rs`)**
  - Port every guardrail from `c989m/restore.py`: sizes, `aa 55` tails, 159 keymap slot encodings, 20 lighting presets + zero padding `320..512` + 144 `0x80` LED prefixes + chunk 17 active record & zero tail, wheel `0..=5` bounds.
- [ ] **T1.3 — Unit Tests (`protocol.rs`, `validation.rs`)**
  - Verify stale `04 18 00 ff` recovery, checksum-mismatch commit abort before `04 f0`, read-back mismatch error, and all 5 real `backups/*.bin` passing with 0 errors/warnings + every corruption guardrail rejecting writes.

### Specialist 1B: Keymap, Codec, Physical Geometry & Diff Engineer
- **Owns exclusively:** `rust/crates/c989m-core/src/codec.rs`, `rust/crates/c989m-core/src/keymap.rs`, `rust/crates/c989m-core/src/layout.rs`, `rust/crates/c989m-core/src/diff.rs`
- **Forbidden:** `Cargo.toml`, `lib.rs`, `protocol.rs`, `validation.rs`, `profile.rs`, `backup.rs`, `probe.rs`, `diagnostics.rs`, any Python files, any live `/dev/hidraw*` access
- **Refs:** `REQUIREMENTS.md §3 (FR-2, FR-3, FR-4.4)`, `DESIGN.md §2.2, §4`, `IMPLEMENTATION.md §2.3`, `RUST_BLUEPRINT.md §1–2`, Python parity reference `c989m/codec.py` & `c989m/keymap.py`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-core --all-targets -- -D warnings && cargo test -p c989m-core codec:: keymap:: layout:: diff::`
- [ ] **T1.4 — Entry Codec (`codec.rs`)**
  - Full parse/format for `KeyBinding` (`default`, `blank`, `mouse:*`, `consumer:0xXXXX`, `ctrl+shift+key`, `f13`–`f24`, `raw:*`), `LightMode` (all 20 modes), `LightRecord`, `WheelFunc`, `Rgb`.
- [ ] **T1.5 — 159-Slot Keymap & 144-Slot LED Matrix (`keymap.rs`)**
  - 1:1 parity with `c989m/keymap.py` (all 114 mapped keys, 13 keymap-verified, 22 LED-verified including all 18 live-probed slots, `"0"`–`"9"` number keys vs `"slot0"`–`"slot158"` raw indices, aliases).
- [ ] **T1.6 — Physical Split Ergonomic Geometry (`layout.rs`)**
  - Exact `PhysicalKey` coordinates for all 5 clusters (2×5 left macro/edit block with `LFn` + locked `☀`, split left/right main halves with split spacebars, system/nav cluster, numpad with tall 2u `+`/`Enter` & wide 2u `0`) + all 7 `LightingZone` presets (`All`, `Wasd`, `Qwerdf`, `Digits`, `Numpad`, `Macros`, `Arrows`).
- [ ] **T1.7 — Semantic Diff Engine (`diff.rs`)**
  - Byte-level + human-readable `TableDiff` / `DeviceDiff` across all 5 tables.
- [ ] **T1.8 — Unit Tests (`codec.rs`, `keymap.rs`, `layout.rs`, `diff.rs`)**
  - Cross-check against `backups/fn_0x26.bin`, `top_0x10.bin`, `lighting_0x12.bin`; assert zero overlapping `PhysicalKey` rects and full slot bijection.

### Specialist 1C: Profile, Backup, Probe & Diagnostics Engineer
- **Owns exclusively:** `rust/crates/c989m-core/src/profile.rs`, `rust/crates/c989m-core/src/backup.rs`, `rust/crates/c989m-core/src/probe.rs`, `rust/crates/c989m-core/src/diagnostics.rs`
- **Forbidden:** `Cargo.toml`, `lib.rs`, other specialists' `.rs` files, any Python files, any live `/dev/hidraw*` writes or `sudo` calls
- **Refs:** `REQUIREMENTS.md §3 (FR-6..FR-9)`, `DESIGN.md §2.2`, `IMPLEMENTATION.md §2.4–2.5`, `RUST_BLUEPRINT.md §1–2, §4`, Python parity reference `c989m/profile.py`, `c989m/restore.py`, `c989m/probe.py`, `examples/profile.toml`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-core --all-targets -- -D warnings && cargo test -p c989m-core profile:: backup:: probe:: diagnostics::`
- [ ] **T1.9 — Declarative Profile Engine & Library (`profile.rs`)**
  - 100% `c989mctl`-compatible TOML & JSON parser (`deny_unknown_fields`, structured + flat shorthand keymaps, `base` modes `keep`/`default`/`clear`/`#RRGGBB`), diff-only planner, idempotent TOML/JSON exporter, and atomic-write `ProfileLibrary` (`~/.config/c989m/profiles/`).
- [ ] **T1.10 — Backup & Validated Restore (`backup.rs`)**
  - Atomic 5-file `.bin` dump, directory/single-file discovery, pre-flight validation of all selected files before any write, diff-only restore with optional read-back verify.
- [ ] **T1.11 — 6-Color Visual LED Probe (`probe.rs`)**
  - `PROBE_PALETTE`, curated groups (`uncertain`, `macros`, `nav`, `numpad`, `bottom`, `row0`..`row6`, `inferred`, `all`), validated probe lighting table builder, atomic recovery backup preservation (`~/.cache/c989m/probe-restore-0x12.bin`), and restore.
- [ ] **T1.12 — Linux Read-Only Diagnostics (`diagnostics.rs`)**
  - `#[cfg(target_os = "linux")]` USB `0c45:8006` detection, `if00` `/dev/hidraw*` `O_RDWR` permission probe, `report_descriptor[60] == 0xff` HID-BPF check, exact copyable fix commands, and non-Linux stub.
- [ ] **T1.13 — Unit & Python Parity Tests (`profile.rs`, `backup.rs`, `probe.rs`, `diagnostics.rs`)**
  - Load `../../examples/profile.toml` against `MemoryDevice::from_backup_dir("../../backups")` → assert **0 changes / 0 writes**; test export → re-parse → re-plan idempotency; test atomic writes and corrupt-backup zero-write abort.

---

## Gate 1 — Observer Audit of `c989m-core` (Read-Only Reviewer)

- **Role:** Read-only Neon Observer (edits nothing; files structured pass/fail report with exact file:line findings)
- **Refs:** `REQUIREMENTS.md`, `DESIGN.md §2`, `IMPLEMENTATION.md §2, §4`, `RUST_BLUEPRINT.md §1–4, §6`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test -p c989m-core` + Python cross-validation (`./c989mctl profile validate` on a Rust-exported TOML & JSON profile)

- [ ] **T1.G — Core Audit & Cross-Language Parity Gate**
  - Fresh read-only Observer verifies:
    - `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test -p c989m-core` all pass cleanly.
    - Zero `unsafe`, zero prod `.unwrap()`/`.expect()`/`.panic!()`, exhaustive matches, RAII lock guard.
    - Cross-check: export a TOML & JSON profile from `c989m-core` and validate it with Python `./c989mctl profile validate`!
  - Fix any findings before starting Wave 2.

---

## Wave 2 — `c989m-gui` Implementation (3 Parallel Specialists, Disjoint Files)

### Specialist 2A: Background HID Worker, State Engine & App Shell Engineer
- **Owns exclusively:** `rust/crates/c989m-gui/src/worker.rs`, `rust/crates/c989m-gui/src/state.rs`, `rust/crates/c989m-gui/src/app.rs`, `rust/crates/c989m-gui/src/main.rs`
- **Forbidden:** `Cargo.toml`, `c989m-core/*`, `theme.rs`, `widgets/*`, `views/*`, any blocking I/O on the UI thread
- **Refs:** `REQUIREMENTS.md §3 (FR-1, FR-6.3–6.6), §5 (NFR-2)`, `DESIGN.md §1, §3.3, §5`, `IMPLEMENTATION.md §3.1–3.2`, `RUST_BLUEPRINT.md §1, §3`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-gui --all-targets -- -D warnings && cargo test -p c989m-gui state:: worker::`
- [ ] **T2.1 — Serialized HID Worker (`worker.rs`)**
  - Single-thread worker processing `WorkerCmd` (`ConnectLive`, `SwitchToDemo`, `ReadAll`, `ApplyDiff`, `BackupAll`, `RestoreBackup`, `ProbeLight`, `ProbeRestore`, `RunDiagnostics`, `Shutdown`), emitting `WorkerEvent` + `ctx.request_repaint()`.
  - Non-blocking file-dialog helper spawning `rfd::FileDialog` on a background thread so the UI never stalls.
- [ ] **T2.2 — Shadow State, `UiAction` Reducer & Undo Stack (`state.rs`)**
  - `AppState` managing `snapshot`, `working`, cached `DeviceDiff`, 32-step `Ctrl+Z` undo stack, `UiAction` enum & central reducer, toast queue, and modal visibility.
- [ ] **T2.3 — App Shell, CLI Flags & Screenshot Driver (`app.rs`, `main.rs`)**
  - `eframe::App` with top header bar (brand mark, Top/Fn pill, clickable Hardware Status Pill, Pending Diff badge, Discard, Apply), 56px vector-icon nav rail, busy progress bar, keyboard shortcuts (`Ctrl+Z`, `Esc`), `--demo`, and deterministic `--screenshot-dir <dir>` capture mode (renders each tab & modal to PNG for Gate 2 visual inspection!).
- [ ] **T2.4 — Headless State & Worker Tests (`state.rs`, `worker.rs`)**
  - Verify edit → live `DeviceDiff` → undo/discard → `WorkerCmd::ApplyDiff` on `MemoryDevice` writes only changed tables and emits clean progress events.

### Specialist 2B: Unified Hardware Canvas Specialist (Single Visual Owner)
- **Owns exclusively:** `rust/crates/c989m-gui/src/widgets/keyboard_canvas.rs`, `rust/crates/c989m-gui/src/widgets/smart_wheel.rs`, `rust/crates/c989m-gui/src/widgets/color_picker.rs`, `rust/crates/c989m-gui/src/widgets/mod.rs`
- **Forbidden:** `Cargo.toml`, `c989m-core/*`, `widgets/chrome.rs`, `views/*`, `worker.rs`, `app.rs`, per-frame texture rebuilds, raw emoji UI chrome
- **Refs:** `REQUIREMENTS.md §3 (FR-2, FR-4.2, FR-4.4, FR-5), §5 (NFR-1)`, `DESIGN.md §3.1–3.2, §4`, `IMPLEMENTATION.md §3.3`, `RUST_BLUEPRINT.md §3, §5`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-gui --all-targets -- -D warnings && cargo test -p c989m-gui widgets::`
- [ ] **T2.5 — Interactive Split Ergonomic Keyboard Canvas (`keyboard_canvas.rs`)**
  - Scaled `1u` layout renderer with desk-mat frame, drop shadows, 3D beveled keycaps, live LED bloom + auto-contrasting legends, cyan selection ring, magenta staged-change dot, red-locked `LFn`/`☀`/`RFn` styling, rich hover tooltips (slot, row/col, verified/inferred status), click select, and smooth click-drag / right-click-erase painting in `User define` mode.
  - Pure action-returning signature (`&AppState` → `Vec<UiAction>`).
- [ ] **T2.6 — Metallic Radial Smart Wheel (`smart_wheel.rs`)**
  - Concentric machined dial with 24 ticks, 4 glowing selectable orbs (`1`–`4`) with bent leader lines to function dropdowns.
- [ ] **T2.7 — Cached HSV Color Wheel (`color_picker.rs`)**
  - Cached `256×256` anti-aliased HSV disc `TextureHandle`, value bar, 8 curated swatches, synced `#RRGGBB` + `R`/`G`/`B` controls, and `Full spectrum` toggle.

### Specialist 2C: Inspector Views & Native Modals Engineer
- **Owns exclusively:** `rust/crates/c989m-gui/src/views/*` (`mod.rs`, `profiles.rs`, `layout.rs`, `lighting.rs`, `wheel.rs`, `probe.rs`, `system.rs`, `apply_modal.rs`, `setup_modal.rs`)
- **Forbidden:** `Cargo.toml`, `c989m-core/*`, `widgets/*`, `worker.rs`, `app.rs`, direct HID calls, blocking `rfd` calls on UI thread, raw emoji chrome
- **Refs:** `REQUIREMENTS.md §3 (FR-3..FR-10), §6`, `DESIGN.md §3.3–3.4`, `IMPLEMENTATION.md §1.1, §3.2`, `RUST_BLUEPRINT.md §3, §5`
- **Rule:** Compose strictly from Wave 0's `widgets/chrome.rs` primitives and return `Vec<UiAction>`—zero direct HID calls, zero blocking I/O.
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy -p c989m-gui --all-targets -- -D warnings && cargo test -p c989m-gui`
- [ ] **T2.8 — Profiles & Layout Views (`profiles.rs`, `layout.rs`)**
  - Profile library sidebar (Load, New, Duplicate, Rename, Delete, Import/Export TOML & JSON) + Profile overview.
  - Top/Fn keymap inspector: organized key palette (Standard + `F13`–`F24` + Modifier Chord toggles + Mouse + Consumer Media + Blank/Default) + inline `F13`–`F24` HID-BPF hint banner linking to Setup Modal.
- [ ] **T2.9 — Lighting & Smart Wheel Views (`lighting.rs`, `wheel.rs`)**
  - 2×10 effect grid (all 20 modes), Color Picker integration, Brightness (`0..6`) & Speed (`0..9`) step bars, and `User define` Lighting Zone quick-paint buttons (`All`, `WASD`, `QWERDF`, `0–9`, `Numpad`, `Macros`, `Arrows`, `Invert`, `Clear`).
  - Smart Wheel view pairing `widgets::smart_wheel` with `widgets::color_picker`.
- [ ] **T2.10 — Probe, System & Modals (`probe.rs`, `system.rs`, `apply_modal.rs`, `setup_modal.rs`)**
  - Matrix Probe tab (verification progress bar, group selector, 6-color legend table, Light Batch & Restore Original Lighting buttons).
  - System tab (device identity, Live/Demo toggle, Backup All, Restore from Backup, Reset Top/Fn to Defaults, read-only `0x16` inspector, MIT license & version).
  - **Review & Apply Modal:** Per-table `[FLASH]` / `[SKIP]` summary with exact semantic diff + live chunk progress.
  - **Native Linux Setup Checklist Modal:** Live USB / `udev` / `HID-BPF` status cards, copyable shell commands with one-click `ctx.copy_text(...)`, and **Re-check** button.

---

## Gate 2 — Observer Code + Visual Screenshot Audit (Read-Only Reviewer)

- **Role:** Read-only Neon Observer (audits code + visually inspects every rendered PNG via `read_file`)
- **Refs:** `REQUIREMENTS.md`, `DESIGN.md §3–5`, `IMPLEMENTATION.md §3–4`, `RUST_BLUEPRINT.md §1–6`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` + visual inspection of all 8 `--demo --screenshot-dir` PNGs (`profiles`, `layout`, `lighting`, `wheel`, `probe`, `system`, `apply_modal`, `setup_modal`)

- [ ] **T2.G1 — Static & Architecture Audit**
  - Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
  - Verify zero `unsafe`, zero prod `.unwrap()`/`.expect()`, zero blocking UI calls, zero raw emoji chrome, and 100% adherence to `REQUIREMENTS.md` (including zero daemon code).
- [ ] **T2.G2 — Visual Screenshot Inspection**
  - Run `c989m-gui --demo --screenshot-dir <scratch>/screenshots` to capture PNGs of every tab (`profiles`, `layout`, `lighting`, `wheel`, `probe`, `system`) plus `apply_modal` and `setup_modal`.
  - Observer visually inspects every PNG for typography legibility, keycap alignment/contrast, spacing balance, LED glow clarity, and clipping—producing a concrete polish list.

---

## Wave 3 — Polish, Packaging & Final Verification (Coordinator)

- **Refs:** `REQUIREMENTS.md §5–6`, `IMPLEMENTATION.md §3.4, §4`, `RUST_BLUEPRINT.md §6`
- **Done Gate:** `cd rust && cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo build --release --workspace` + `python3 -m unittest discover -s tests -v` + live read-only hardware diagnostics smoke check (zero unprompted flash writes)

- [ ] **T3.1 — Visual & Audit Polish Pass**
  - Resolve every finding from Gate 2 (code + visual screenshots) and re-capture screenshots to confirm fixes.
- [ ] **T3.2 — Packaging & Documentation**
  - Files: `packaging/PKGBUILD-gui`, `packaging/install-user.sh` (add optional `--gui` flag to symlink `c989m-gui` + install `c989m.desktop` into `~/.local/share/applications/` without `sudo`), `PROTOCOL.md` (link to `docs/` and `c989m-gui`).
- [ ] **T3.3 — Full Release Build & Live Read-Only Smoke Test**
  - `cargo build --release --workspace`
  - `python3 -m unittest discover -s tests -v` (confirm all 99+ Python tests still pass)
  - Live read-only smoke test on host C989M (`c989m-gui` diagnostics & live table read — zero unprompted flash writes!).
