# Cloud Nine C989M GUI — Implementation Specification

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → [DESIGN.md](DESIGN.md) → **IMPLEMENTATION.md** → `TASKS.md`
- **Engineering Guardrails:** [RUST_BLUEPRINT.md](RUST_BLUEPRINT.md) (mandatory compiler lints, `egui` action pattern, RAII locking, and multi-agent Observer audit rules)
- **Status:** Approved v1 (Phase 3 locked — aligned with `RUST_BLUEPRINT.md`)
- **Target Toolchain:** Rust `1.89+` (verified local: `rustc 1.100.1`, `cargo 1.100.1`, Edition `2024`)
- **Host Native Libraries (Arch/CachyOS):** `hidapi-hidraw` (`0.15.0`), `libudev` (`262`), `wayland-client` (`1.26.0`), `xkbcommon` (`1.13.3`)

---

## 1. Cargo Workspace Layout & Dependencies

### 1.1 Directory Tree (`rust/`)

```
rust/
├── Cargo.toml
├── Cargo.lock
├── assets/
│   ├── fonts/
│   │   ├── FiraSans-Regular.ttf       # SIL OFL 1.1 (UI sans)
│   │   ├── FiraSans-SemiBold.ttf      # SIL OFL 1.1 (UI headings/legends)
│   │   ├── DejaVuSansMono.ttf         # Bitstream Vera/DejaVu (hex, slots, commands)
│   │   └── LICENSES.txt
│   └── c989m.desktop                  # Desktop launcher entry for Linux app menus
└── crates/
    ├── c989m-core/
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── protocol.rs            # TableId, TableSpec, DeviceTransport, SonixDevice, HidapiTransport, MockHidTransport, MemoryDevice
    │       ├── validation.rs          # Strict 5-table structural validators (mirrors c989m/restore.py)
    │       ├── codec.rs               # KeyBinding, LightMode, LightRecord, WheelFunc, Rgb, parse/format
    │       ├── keymap.rs              # 159-slot keymap & 144-slot LED maps (1:1 parity with c989m/keymap.py)
    │       ├── layout.rs              # Physical 2D split ergonomic geometry & LightingZone presets
    │       ├── diff.rs                # Byte-level & semantic TableDiff / DeviceDiff
    │       ├── profile.rs             # TOML/JSON profile schema, diff-only planner, exporter, ProfileLibrary
    │       ├── backup.rs              # 5-file .bin backup writer & strictly validated restore
    │       ├── probe.rs               # 6-color LED batch planner, recovery backup & restore
    │       └── diagnostics.rs         # Linux read-only USB/udev/HID-BPF checks + cross-platform stub
    └── c989m-gui/
        ├── Cargo.toml
        └── src/
            ├── main.rs                # eframe entry, CLI args (--demo, --screenshot-dir), window config
            ├── app.rs                 # eframe::App impl, top bar, nav rail, view router, action dispatcher, toasts
            ├── state.rs               # AppState, UiAction enum, DeviceSnapshot, WorkingTables, live diff, Undo/Discard
            ├── theme.rs               # Custom dark charcoal + cyan/magenta Visuals, embedded fonts, vector icons
            ├── worker.rs              # Background HID thread (mpsc WorkerCmd / WorkerEvent + request_repaint)
            ├── widgets/
            │   ├── mod.rs
            │   ├── chrome.rs          # Shared UI primitive kit (section_card, pill_button, segmented_toggle, status_badge, step_bar)
            │   ├── keyboard_canvas.rs # Custom Painter split keyboard canvas (hover, select, drag-paint, glow)
            │   ├── smart_wheel.rs     # Custom Painter metallic notched radial dial + 4 color nodes
            │   └── color_picker.rs    # Cached HSV color wheel texture + swatches + hex/RGB inputs
            └── views/
                ├── mod.rs
                ├── profiles.rs        # Profile library sidebar + overview (keyboard + mini wheel)
                ├── layout.rs          # Top/Fn layer remapper + key palette + chords + F13-F24 warning
                ├── lighting.rs        # 20-effect grid + color wheel + zones + brightness/speed sliders
                ├── wheel.rs           # Smart Wheel radial editor + slot function/color controls
                ├── probe.rs           # 6-color LED verification batches + backup/restore controls
                ├── system.rs          # Device info, live/demo toggle, backup/restore, 0x16 read-only view
                ├── apply_modal.rs     # Review & Apply diff modal + live chunk progress bar
                └── setup_modal.rs     # Native Linux Setup Checklist modal (Copy Command + Re-check)
```

### 1.2 Crate Dependency Matrix

**`c989m-core/Cargo.toml` (lean, zero UI deps):**
- `hidapi` (`default-features = false`, Linux feature `linux-shared-hidraw`; on non-Linux targets, default native backend) — uses system `hidapi-hidraw` so it works directly with `/dev/hidraw*` `uaccess` rules without `libusb` exclusive-interface conflicts.
- `serde` (`derive`), `serde_json`, `toml` — 100% compatible TOML/JSON profile parsing & serialization.
- `thiserror` — typed `CoreError` / `ProtocolError` enums.
- `directories` — XDG config/cache paths (`~/.config/c989m`, `~/.cache/c989m`).
- Standard library `std::fs::File::lock_exclusive` (stabilized in Rust 1.89+) or `libc::flock` on Linux for `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock` coordination with `hypr/c989m-hook.sh`.

**`c989m-gui/Cargo.toml` (single native binary, zero GTK/Qt/WebKit):**
- `c989m-core = { path = "../c989m-core" }`
- `eframe` (`default-features = false`, features: `["glow", "wayland", "x11"]`) + matching `egui` — native Wayland & X11 OpenGL rendering, ~5–12 MB stripped release binary.
- `rfd` (`default-features = false`, features: `["xdg-portal"]`) — native file picker dialogs via `xdg-desktop-portal` over D-Bus (works cleanly on Hyprland/KDE/GNOME with **zero GTK dependency**).
- Built-in `egui::Context::copy_text(...)` for one-click clipboard copy in the Setup Checklist modal (no extra clipboard crate needed).

---

## 2. `c989m-core` Detailed Implementation

### 2.1 Wire Protocol & Transport (`protocol.rs`)

```rust
pub const VID_SONIX: u16 = 0x0C45;
pub const PID_C989M: u16 = 0x8006;
pub const CONFIG_INTERFACE: i32 = 0;
pub const PACKET_PACING_MS: u64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableId { Top, Lighting, Settings, Wheel, Fn }

pub struct TableSpec {
    pub id: TableId,
    pub name: &'static str,       // "top", "lighting", "settings", "wheel", "fn"
    pub filename: &'static str,   // "top_0x10.bin", ...
    pub read_op: u8,              // 0x10, 0x12, 0x16, 0x24, 0x26
    pub write_op: u8,             // 0x11, 0x13, 0x17, 0x25, 0x27
    pub chunks: u8,               // 10, 18, 1, 1, 10
    pub tail_offset: Option<usize>, // Some(638), None, Some(62), Some(62), Some(638)
}
```

**Transport abstraction (`DeviceTransport`):**
```rust
pub trait DeviceTransport: Send {
    fn send_feature(&mut self, data64: &[u8; 64]) -> Result<(), ProtocolError>;
    fn get_feature(&mut self) -> Result<[u8; 64], ProtocolError>;
}
```
- **`HidapiTransport`:**
  - Enumerates `hidapi::HidApi::new()` for `(VID_SONIX, PID_C989M)` where `interface_number() == CONFIG_INTERFACE` (on Linux, verifies sysfs `bInterfaceNumber == "00"` if needed).
  - Prepend Report ID `0x00` to construct the 65-byte buffer for both `send_feature_report(&buf65)` and `get_feature_report(&mut buf65)`, returning `buf65[1..65]`.
  - Sleeps `Duration::from_millis(20)` after each report transfer (matching verified `c989mctl` timing).
  - On Linux, acquires an advisory lock on `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock` (polling with a 5 s deadline) for the duration of each `read_table` / `write_table` transaction.
- **`SonixDevice<T: DeviceTransport>` Transaction Flow:**
  1. `open_session()`: send `04 18 00...` → get reply; if reply[0..4] == `[0x04, 0x18, 0x00, 0xff]`, resend `04 18 00...` once; assert `[0x04, 0x18, 0x00, 0x01]`.
  2. `read_table(table, on_progress)`:
     - `open_session()`
     - send `[0x04, spec.read_op, 0, 0, 0, 0, 0, 0, spec.chunks, 0...]`
     - `first = get_feature()`; if `first[0..2] == [0x04, spec.read_op] && first[3] == 0xff`, return `ReadNack`.
     - read remaining `spec.chunks - 1` chunks, invoking `on_progress(chunk_idx, spec.chunks)`.
     - send `04 02 00...` → require `[0x04, 0x02, 0x00, 0x01]`, unpack LE `u16` at `[4..6]`, compare against `checksum16(&data)`.
  3. `write_table(table, payload, verify_readback, on_progress)`:
     - **Gate 1:** `validation::validate_table(table, payload)` must have `errors.is_empty()`.
     - **Gate 2:** Caller checks diff; `write_table` still enforces **Gate 3:** `payload.len() == spec.size()`.
     - `open_session()`
     - send `[0x04, spec.write_op, 0, 0, 0, 0, 0, 0, spec.chunks, 0...]` → require ACK `[0x04, spec.write_op, 0x00, 0x01]`.
     - send `spec.chunks` × 64-byte slices, invoking `on_progress`.
     - **Gate 4:** send `04 02 00...` → require `[0x04, 0x02, 0x00, 0x01]` and `dev_sum == checksum16(payload)`; on ANY failure, return `ChecksumMismatch` **without sending `04 f0`!**
     - **Gate 5:** send `04 f0 00...` → require `[0x04, 0xf0, 0x00, 0x01]`. If `verify_readback`, call `read_table(table)` and verify `readback == payload`.
- **`MockHidTransport` (State-Machine Simulator):** Implements `DeviceTransport` faithfully simulating the firmware's `04 18` (including optional stale-session `ff` first reply), `04 <op>`, chunk buffer, `04 02` checksum (with injectable corruption for testing commit abort!), and `04 f0` commit—allowing 100% wire-level unit testing without USB hardware.
- **`MemoryDevice`:** Wraps `SonixDevice<MockHidTransport>` preloaded from bundled baseline dumps (`include_bytes!("../../../../backups/top_0x10.bin")`, etc.) for zero-setup **Demo Mode**.

### 2.2 Validation Rules (`validation.rs`)
Exact 1:1 port of `c989m/restore.py`:
- Exact table byte length check (`640`, `1152`, `64`, `64`, `640`).
- `Top` / `Fn`: tail `[638..640] == [0xaa, 0x55]`; inspect 159 × 4-byte slots (`0x00` must be `[0,0,0,0]`, `0x01` mouse `[0x01, 0x01, _, 0x00]`, `0x02` key `[0x02, _, _, 0x00]`, `0x03` consumer `[0x03, _, _, 0x00]`, `0x05` host/blank `[0x05, 0x02|0x03, _, 0x00]`; warn on unknown vendor tags).
- `Settings`: tail `[62..64] == [0xaa, 0x55]`.
- `Wheel`: tail `[62..64] == [0xaa, 0x55]`; 4 slots `[0..16]` must have `func <= 5`.
- `Lighting`:
  - 20 mode presets `[0..320]`: `id == (if i == 19 { 0x80 } else { i + 1 })`, `rainbow <= 1`, `brightness <= 6`, `speed <= 9`, tail `[14..16] == [0xaa, 0x55]`.
  - Zero padding `[320..512]` all `0x00`.
  - 144 per-key LED slots `[512..1088]`: every `slot[0] == 0x80`.
  - Chunk 17 active record `[1088..1104]`: valid mode ID (`1..=19` or `0x80`), `rainbow <= 1`, `brightness <= 6`, `speed <= 9`, tail `[1102..1104] == [0xaa, 0x55]`, and `[1104..1152]` all `0x00`.

### 2.3 Keymap, Codec, & Split 2D Geometry (`keymap.rs`, `codec.rs`, `layout.rs`)
- **`keymap.rs`:** Static table of all 114 mapped slots with exact `slot`, `name`, `aliases`, `section`, `keymap_status`, `led_status`, and `note` mirroring `c989m/keymap.py` (including all 13 keymap-verified and 22 LED-verified slots from live probing!).
- **`codec.rs`:** Bidirectional parsing & formatting for `default`, `blank`, `mouse:*`, `consumer:0xXXXX`, `ctrl+shift+key`, `f13`–`f24`, and `raw:XXXXXXXX`. Preserves `"0"`–`"9"` as number-row keys and `"slot0"`–`"slot158"` as raw slot indices.
- **`layout.rs`:** Defines `PHYSICAL_KEYS: &[PhysicalKey]` in logical `1u` coordinates (total layout span `~25.5u × 6.5u`):
  - **Cluster 1 — Left 2×5 Macro/Edit block** (`x = 0.0..2.0`, `y = 1.25..6.25`):
    - Row 1: `SELECT_ALL` (`90`), `M1` (`17`)
    - Row 2: `COPY` (`18`), `M2` (`35`)
    - Row 3: `PASTE` (`36`), `M3` (`53`)
    - Row 4: `CUT` (`54`), `M4` (`71`)
    - Row 5: `LFN` (`72`, `locked: true`), `BACKLIGHT` (`slot: None`, `locked: true`, label `"☀"`)
  - **Cluster 2 — Left Split Main Half** (`x = 2.6..9.6`, subtle ergonomic splay/stagger matching ErgoFS): `Esc` + `F1–F5`, `` ` 1–6 ``, `Tab Q–T`, `Caps A–G`, `LShift Z–B`, `LCtrl LWin LAlt LSpace(2.75u)`.
  - **Cluster 3 — Right Split Main Half** (`x = 10.6..18.6`, separated by a crisp `1.0u` central ergonomic split channel): `F6–F12`, `7–0 - = Bks(2.0u)`, `Y–P [ ] \(1.5u)`, `H–; ' Enter(2.25u)`, `N–/ RShift(2.75u)`, `RSpace(2.75u) RAlt RFn(locked) Menu RCtrl`.
  - **Cluster 4 — System & Nav Cluster** (`x = 19.0..22.0`): `PrtSc ScrLk Pause`, `Ins Home PgUp`, `Del End PgDn`, inverted-T `↑ ← ↓ →`.
  - **Cluster 5 — Full Numpad** (`x = 22.4..26.4`): `Num / * -`, `7 8 9`, `+(1u×2u)`, `4 5 6`, `1 2 3`, `Enter(1u×2u)`, `0(2u×1u)`, `.`.
  - **Lighting Zone Presets (`LightingZone`):** Static slices of LED slots for `All`, `Wasd` (`W,A,S,D`), `Qwerdf` (`Q,W,E,R,D,F`), `Digits` (`1..0`), `Numpad`, `Macros` (`M1..M4, SELECT_ALL, COPY, PASTE, CUT`), and `Arrows` (`UP, LEFT, DOWN, RIGHT`).

### 2.4 Declarative Profile Engine (`profile.rs`)
- Uses `serde` custom intermediate representation (`RawProfile`) matching `c989m/profile.py` 1:1:
  - Accepts both `[keymap.top]` structured (`base`, `bindings`) and flat shorthand (`M1 = "f13"`).
  - Accepts `rainbow` as `bool` or `0`/`1`, `brightness` (`0..=6`), `speed` (`0..=9`), `color` with or without leading `#`, per-key `"off"` as `#000000`.
  - Unknown top-level or nested keys rejected via `#[serde(deny_unknown_fields)]`.
- `export_profile(&DeviceTables)` emits clean, human-readable TOML and JSON that round-trips with **0 diff / 0 writes**.
- `ProfileLibrary` scans `${XDG_CONFIG_HOME:-~/.config}/c989m/profiles/*.{toml,json}`, supports atomic write-via-temp-file + rename, duplicate, rename, and delete.

### 2.5 Linux Read-Only Diagnostics (`diagnostics.rs`)
- Under `#[cfg(target_os = "linux")]`:
  1. **USB Device Check:** Inspect `/sys/bus/hid/devices/` for entries matching `*:0C45:8006.*`.
  2. **`hidraw` Non-Root Permission Check:** Resolve `/sys/class/hidraw/hidraw*/device/uevent` (`00000C45:00008006`) + parent `bInterfaceNumber == "00"`, then test `OpenOptions::new().read(true).write(true).open("/dev/hidrawX")`. If `ErrorKind::PermissionDenied`, return `CheckStatus::Error` with copyable `udev/70-c989m.rules` install command.
  3. **`F13`–`F24` HID-BPF Check:** Find the 79-byte `report_descriptor` under `/sys/bus/hid/devices/*0C45:8006*/report_descriptor`:
     - `desc[59..62] == [0x2a, 0xff, 0x00]` → `CheckStatus::Ok` ("F13–F24 descriptor patch active").
     - `desc[59..62] == [0x2a, 0x65, 0x00]` → `CheckStatus::Warning` ("Stock descriptor caps keys at Usage 0x65; F13–F24 dropped by Linux hid-input") with copyable `udev-hid-bpf` install command.
- Under `#[cfg(not(target_os = "linux"))]`: returns USB enumeration status via `hidapi` and marks Linux-specific `udev` / `HID-BPF` checks `NotApplicable`.

---

## 3. `c989m-gui` Detailed Implementation

### 3.1 Worker Thread & Channel Protocol (`worker.rs`)

```rust
pub enum WorkerCmd {
    ConnectLive,
    SwitchToDemo,
    ReadAll,
    ApplyDiff {
        snapshot: DeviceTables,
        working: DeviceTables,
        verify_readback: bool,
    },
    BackupAll { dir: PathBuf },
    RestoreBackup {
        source: PathBuf,
        tables: Option<Vec<TableId>>,
        force_all: bool,
        verify_readback: bool,
    },
    ProbeLight {
        batch: ProbeBatch,
        brightness: u8,
        backup_path: PathBuf,
    },
    ProbeRestore { backup_path: PathBuf },
    RunDiagnostics,
    Shutdown,
}

pub enum WorkerEvent {
    Progress { label: String, step: usize, total: usize },
    Connected { mode: ConnectionMode, tables: DeviceTables },
    Applied { written: Vec<TableId>, skipped: Vec<TableId>, tables: DeviceTables },
    BackupSaved { dir: PathBuf, files: usize },
    ProbeLit { backup_path: PathBuf, batch_index: usize },
    ProbeRestored { lighting: Vec<u8> },
    Diagnostics(HostDiagnostics),
    Error { title: String, detail: String },
}
```
- Worker thread holds an owned `Option<ActiveBackend>` (`Live(SonixDevice<HidapiTransport>)` or `Demo(MemoryDevice)`).
- Every `WorkerEvent` sent to the UI channel is immediately followed by `egui_ctx.request_repaint()`.
- On startup, `App::new` immediately dispatches `WorkerCmd::RunDiagnostics` and `WorkerCmd::ConnectLive` (auto-falling back to `Demo` mode if no device or permission denied, with a non-intrusive top-bar pill explaining why!).

### 3.2 Shadow State & Instant Live Diff (`state.rs`)
- `AppState` holds:
  - `snapshot: DeviceTables` (authoritative copy of what is currently on the keyboard / demo device)
  - `working: DeviceTables` (mutated directly by UI controls)
  - `cached_diff: DeviceDiff` (recomputed whenever `working` or `snapshot` changes — takes `< 50 µs` for 2,560 bytes!)
  - `active_tab: NavTab` (`Profiles`, `Layout`, `Lighting`, `Wheel`, `Probe`, `System`)
  - `active_layer: KeyLayer` (`Top`, `Fn`)
  - `selected_key_slot: Option<u8>`
  - `selected_wheel_slot: usize` (`0..4`)
  - `brush_rgb: Rgb` (active color in Lighting / Wheel picker)
  - `busy: Option<BusyProgress>` (disables concurrent flash buttons, renders top progress strip)
  - `show_apply_modal: bool`, `show_setup_modal: bool`, `toasts: Vec<Toast>`
- **Undo / Discard:** Maintain a small ring stack (`Vec<DeviceTables>`, cap 32) on discrete edits so `Ctrl+Z` undo works effortlessly in addition to full **Discard All Changes**!

### 3.3 Custom High-Craft Widgets (`widgets/`)

1. **Split Keyboard Canvas (`keyboard_canvas.rs`):**
   - Responsive layout: fits `26.4u × 6.5u` cleanly into the allocated upper canvas rect with centered padding.
   - Multi-layer `egui::Painter` rendering per keycap:
     1. Subtle dark drop shadow (`+1.5 px` Y offset)
     2. Keycap skirt (`keycap_base`, rounded `5 px`)
     3. Inset top face (`keycap_face`, inset `2.5 px` horizontally, `2 px` top / `4 px` bottom for authentic tactile 3D keycap profile!)
     4. **Lighting Glow (Lighting View):** In `User define`, paints an outer ambient bloom rect (low alpha RGB) + tinted inner keycap face and crisp contrast-adjusted legend (automatically switches legend text to dark `#0F172A` on bright white/yellow LEDs and light `#F1F5F9` on dark/off LEDs so text is ALWAYS readable!).
     5. **State Badges:** Cyan outer ring (`2 px`) when selected; glowing magenta corner dot (`4 px`) when staged edits differ from `snapshot`; subtle amber tint/dot if slot is `inferred` (shown in tooltip); red lock styling on `LFn`, `☀`, `RFn` in Layout mode.
   - **Drag Painting:** In `Lighting` view + `User define` mode, track pointer drag across key rects—every entered keycap paints with `brush_rgb` (primary button) or erases to `#000000` (secondary button), pushing one undo snapshot at drag-start.

2. **HSV Color Wheel (`color_picker.rs`):**
   - Generates a `256 × 256` anti-aliased RGBA `ColorImage` hue-saturation disc once and caches it in `egui::TextureHandle` (`TextureOptions::LINEAR`).
   - Renders crisp cursor ring at `(h, s)` polar coordinates, paired with a value/brightness bar, 8 curated swatches (White, Cyan, Magenta, Red, Orange, Yellow, Green, Blue), `#RRGGBB` text input, and `R`/`G`/`B` drag fields.

3. **Radial Smart Wheel (`smart_wheel.rs`):**
   - Custom `Painter` concentric metallic dial (`r_outer = 54 px`, `r_inner = 38 px`, 24 machined ticks, center label *"Smart Wheel"*).
   - 4 clickable colored orbs at `(-135°, 135°, -45°, 45°)` with glowing ring highlight on the selected slot and crisp elbow leader lines to each slot's function selector dropdown.

### 3.4 Packaging & Desktop Integration
- **Binary:** `cargo build --release -p c989m-gui` outputs `rust/target/release/c989m-gui`.
- **Desktop Entry (`rust/assets/c989m.desktop`):** Standard XDG desktop entry (`Categories=Utility;HardwareSettings;`, `Exec=c989m-gui`) so users can launch *Cloud Nine C989M* directly from Hyprlauncher / GNOME / KDE without touching a terminal.
- **Arch/CachyOS Packaging:** Add `packaging/PKGBUILD-gui` (or split package option in `packaging/PKGBUILD`) building `c989m-gui` cleanly offline/with Cargo, plus optional `--gui` flag in `packaging/install-user.sh` to symlink `c989m-gui` into `~/.local/bin/` and install `c989m.desktop` into `~/.local/share/applications/` (zero `sudo`!).

---

## 4. Verification & Cross-Language Parity Test Plan

| Layer | Test Method | What It Proves |
| :--- | :--- | :--- |
| Wire protocol | `c989m-core` unit tests with `MockHidTransport` | `04 18` stale-session `ff` retry, chunk count enforcement, `04 02` mismatch aborts BEFORE `04 f0`, read-back verification |
| Validation | Unit tests against `../../backups/*.bin` + mutated images | All 5 real dumps pass; bad sizes, tails, lighting padding/prefixes, and wheel bounds are rejected |
| Python ↔ Rust parity | Cross-fixture test loading `../../examples/profile.toml` + `../../backups/*.bin` | Rust `plan_profile` produces **0 changes / 0 writes** against baseline backups; exported TOML/JSON parses cleanly in Python `c989m.profile` |
| Keymap & Geometry | Unit tests in `keymap.rs` & `layout.rs` | All 13 keymap-verified + 22 LED-verified slots match `c989m/keymap.py`; zero overlapping physical key rects; every non-locked key maps to a valid slot |
| GUI State & Worker | Headless tests in `c989m-gui` | Staged edits → live `DeviceDiff` → Undo/Discard → background `WorkerCmd::ApplyDiff` on `MemoryDevice` flashes only changed tables |
| Live Smoke Check | Launch `c989m-gui --demo` and live read-only connect | Clean Wayland/Hyprland window, crisp typography, diagnostics status pill accurate, zero panics |
