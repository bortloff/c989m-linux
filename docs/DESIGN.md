# Cloud Nine C989M GUI — Architecture & UX Design

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → **DESIGN.md** → `IMPLEMENTATION.md` → `TASKS.md`
- **Status:** Approved v1 (Phase 2 locked — open to revision if Implementation surfaces new priorities)
- **License:** MIT

---

## 1. High-Level Architecture

The Rust extension lives in a dedicated Cargo workspace at `rust/` inside `c989m-linux`, keeping the existing Python CLI (`c989m/`, `c989mctl`), OS patches (`bpf/`, `udev/`), and Hyprland Lua drop-in (`hypr/`) cleanly intact and 100% file-compatible.

```
c989m-linux/
├── c989m/                 # Existing Python stdlib CLI package (unchanged)
├── backups/               # Shared baseline .bin dumps (also used as Demo Mode & test fixtures)
├── examples/              # Shared declarative TOML/JSON profiles
├── docs/                  # REQUIREMENTS.md, DESIGN.md, IMPLEMENTATION.md, TASKS.md
└── rust/                  # Cargo workspace (MIT)
    ├── Cargo.toml
    ├── crates/
    │   ├── c989m-core/    # Pure Rust library: SONiX protocol, validation, matrix, profiles, probe, diagnostics
    │   └── c989m-gui/     # Native egui/eframe desktop binary (`c989m-gui`)
    └── assets/            # Embedded fonts (Inter + JetBrains Mono) & app icon
```

### Architectural Separation of Concerns

![Cloud Nine C989M Rust Architecture Blueprint](DESIGN.png)

```mermaid
flowchart LR
    subgraph GUI["c989m-gui (eframe / egui — 60fps UI Thread)"]
        Views["Views & Custom Widgets<br/>(Split Keyboard, Smart Wheel, Color Wheel, Diff Review, Setup Modal)"]
        State["AppState<br/>(DeviceSnapshot vs Staged WorkingTables + Live Diff)"]
        Views <--> State
    end

    subgraph Worker["Background HID Worker Thread"]
        Loop["Serialized Command Loop<br/>(single handle / mutex)"]
    end

    subgraph Core["c989m-core (Zero-UI Rust Library)"]
        Proto["protocol + validation<br/>(04 18 / 04 op / 04 02 / 04 f0)"]
        Model["keymap + codec + layout geometry"]
        Prof["profile (TOML/JSON) + backup + probe"]
        Diag["diagnostics (Linux USB/udev/BPF)"]
    end

    subgraph Transport["DeviceTransport Trait"]
        Live["HidapiTransport<br/>(USB 0c45:8006 if00)"]
        Mock["MemoryDevice<br/>(Demo Mode & Unit Tests)"]
    end

    State -- "WorkerCmd (mpsc)" --> Loop
    Loop -- "WorkerEvent + request_repaint()" --> State
    Loop --> Core
    Proto --> Transport
    Transport --> Live
    Transport --> Mock
```

**Core design invariants:**
1. **`c989m-core` has zero UI dependencies** (`egui` never leaks into core). Every protocol guardrail, table validator, profile parser, and diff engine is independently testable via `cargo test` against `MemoryDevice`.
2. **All USB HID I/O happens off the UI thread** in a single serialized worker thread. Since SONiX feature reports require a ~20 ms pacing delay per 64-byte chunk (~0.5–1.0 s per table), keeping I/O asynchronous prevents frame stalls and guarantees `04 18` sessions can never interleave.
3. **Staged Editing + Explicit Diff-Only Flashing:** Every UI interaction mutates an in-memory `DeviceTables` buffer (totaling just 2,560 bytes across all 5 tables). Live diffing against the last-read `DeviceSnapshot` runs instantaneously in microseconds, showing the exact changed tables before the user clicks **Apply**.

---

## 2. `c989m-core` Library Design

### 2.1 Module Breakdown

| Module | Responsibility | Key Types / Contracts |
| :--- | :--- | :--- |
| `protocol` | Wire constants, 16-bit LE checksum, `DeviceTransport` trait, `SonixSession` transaction engine, `MemoryDevice` | `TableId` (`Top`, `Lighting`, `Settings`, `Wheel`, `Fn`), `TableSpec`, `DeviceTables`, `DeviceTransport`, `HidapiTransport`, `MemoryDevice`, `ProtocolError` |
| `validation` | Strict pre-flight structural validators (exact mirror of `c989m/restore.py`) | `ValidationResult { valid, errors, warnings, checksum }`, `validate_table(id, &[u8])` |
| `codec` | Encoding/decoding of 4-byte keymap entries, 16-byte lighting mode records, 4-byte Smart Wheel records, RGB hex | `KeyBinding` enum (`Default`, `Blank`, `Key { mods, usage }`, `Mouse(u8)`, `Consumer(u16)`, `HostTrigger(u8)`, `Raw([u8; 4])`), `LightMode`, `LightRecord`, `WheelFunc`, `WheelSlot`, `Rgb` |
| `keymap` | 159-slot keymap & 144-slot LED matrices (exact parity with `c989m/keymap.py`), confidence metadata, aliases | `SlotInfo`, `VerificationStatus` (`Verified`, `Inferred`), `resolve_key_slot`, `resolve_led_slot`, `slot_label` |
| `layout` | Physical 2D ergonomic geometry of the Cloud Nine C989M for rendering & hit-testing | `PhysicalKey { id, label, sublabel, slot: Option<u8>, x, y, w, h, angle_deg, cluster, locked }`, `LightingZone` presets (`All`, `Wasd`, `Qwerdf`, `Digits`, `Numpad`, `Macros`, `Arrows`) |
| `diff` | Byte-level + semantic diff between two `DeviceTables` snapshots | `TableDiff { table, changed_bytes, details: Vec<String> }`, `DeviceDiff` |
| `profile` | 100% `c989mctl`-compatible TOML & JSON declarative profiles + local profile library manager | `Profile`, `load_profile`, `export_profile`, `plan_profile`, `ProfileLibrary` (`~/.config/c989m/profiles/`) |
| `backup` | 5-table `.bin` directory / single-file discovery, pre-flight validation, diff-only restore | `discover_backups`, `write_backup`, `plan_restore`, `apply_restore` |
| `probe` | 6-color batch LED verification engine with mandatory pre-write backup & restore | `PROBE_PALETTE`, `ProbeGroup`, `ProbeBatch`, `build_probe_lighting`, `save_original_lighting` |
| `diagnostics` | Read-only host environment checks (`#[cfg(target_os = "linux")]` + stub on other OSes) | `HostDiagnostics`, `CheckStatus` (`Ok`, `Warning`, `Error`, `NotApplicable`), `DiagnosticCheck { title, status, summary, fix_command }` |

### 2.2 Cross-Language Compatibility Contract (Python `c989mctl` ↔ Rust `c989m-core`)
- **Binary backups (`.bin`):** Identical filenames (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`), identical byte layouts, identical `0xaa 0x55` tail positions, and identical 16-bit byte-sum checksums.
- **Declarative profiles (`.toml` / `.json`):** Exact same section schema (`[meta]`, `[lighting]`, `[lighting.per_key]`, `[wheel]`, `[keymap.top]`, `[keymap.fn]`, `[settings]`) and key-spec string syntax (`f13`, `ctrl+shift+x`, `mouse:back`, `consumer:0x0183`, `blank`, `default`, `raw:XXXXXXXX`).
- **Keymap slot table:** Canonical names, aliases, slot numbers, and `verified` vs `inferred` flags stay in strict parity with `c989m/keymap.py` (enforced via shared fixture tests in `cargo test`).
- **HID concurrency:** On Linux, `HidapiTransport` acquires a non-blocking/timed `flock` on `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock`—the **exact same lockfile** used by `hypr/c989m-hook.sh`—so running `c989m-gui` and Hyprland submap hooks simultaneously can never race on a `04 18` HID session!

### 2.3 Device Transaction Safety Pipeline
Every write flow (`Apply`, `Restore`, `Probe`) executes this exact 5-gate pipeline inside `c989m-core`:
1. **Structural Gate:** `validate_table(id, payload)` must return `valid == true` (zero errors).
2. **Diff Gate:** Compare `payload` against live `DeviceSnapshot`; skip unchanged tables (unless user explicitly checks *Force write unchanged* in Restore).
3. **Chunk-Length Gate:** Assert `payload.len() == spec.chunks * 64` (hard compile-time constant per opcode).
4. **Device Checksum Gate:** Send `04 18` → `04 <write_op> ... <chunks>` → chunks → `04 02`; compare device-returned 16-bit LE checksum with local `checksum16(payload)`. Abort before `04 f0` on any mismatch!
5. **Read-Back Gate:** After `04 f0` ACK, optionally read back via `04 <read_op>` and assert byte-for-byte equality with `payload`.

---

## 3. Visual & UX Design System (`c989m-gui`)

### 3.1 Aesthetic Direction: Modern Hardware Studio (High-Contrast Dark + Cyan/Magenta)
Directly addresses the goal of looking **crisp, vibrant, intentional, and approachable** (zero unstyled default-`egui` gray boxes, zero unreadable goth pitch-black mud):

| Token | Hex | Usage |
| :--- | :--- | :--- |
| `bg_canvas` | `#12151B` | App window backdrop & keyboard stage |
| `bg_panel` | `#1A1F28` | Left navigation rail, sidebars, inspector cards |
| `bg_elevated` | `#232A36` | Interactive cards, dropdowns, modal surfaces, segmented controls |
| `border_subtle` | `#2E3748` | Panel dividers, inactive keycap borders |
| `border_strong` | `#46536A` | Focused inputs, hovered keycap edges |
| `keycap_base` | `#262D3B` | Keycap lower bevel / skirt |
| `keycap_face` | `#313A4B` | Keycap top face (tactile inset rect for crisp 3D depth) |
| `keycap_locked` | `#3A232B` | Locked firmware keys (`LFn`, `☀`, `RFn`) with subtle `#F43F5E` border |
| `text_primary` | `#F1F5F9` | Headings, keycap legends, primary labels (high WCAG AAA contrast) |
| `text_secondary` | `#A5B2C6` | Subtitles, metadata, inactive tabs |
| `text_muted` | `#6E7B91` | Hints, matrix coordinates, disabled text |
| `accent_cyan` | `#22D3EE` | Active nav indicator, selected keycap glow ring, sliders, focus states |
| `accent_magenta` | `#E040FB` | Cloud Nine signature accent: modified-key dot, `Fn` layer indicator, primary **Apply** CTA gradient/accent |
| `status_ok` | `#34D399` | Connected / Ready / Verified badges |
| `status_warn` | `#FBBF24` | Unverified (`inferred`) hints, BPF patch missing, pending changes |
| `status_err` | `#F87171` | Validation errors, permission denied, destructive confirm |

### 3.2 Typography & Iconography
- **Embedded Fonts (zero system-font guesswork):**
  - UI Sans: **Inter** (Regular + SemiBold) embedded via `include_bytes!` for crisp labels, headings, and keycap legends.
  - Technical Mono: **JetBrains Mono** embedded for hex codes (`#22D3EE`), slot indices (`slot 17 · r0,c17`), diff previews, and copyable setup commands.
- **Custom Vector Icons:** Crisp geometric `egui::Painter` icons for the 6 nav rail buttons (gear, profile card, keyboard grid, sun/LED, Smart Wheel ring, crosshair probe) plus lock/check/copy icons—never raw Unicode emoji fallback glitches across Linux setups!

### 3.3 Window Layout Blueprint (`1240 × 820` default, responsive down to `960 × 680`)

```
┌──────┬──────────────────────────────────────────────────────────────────────────────┐
│ [C9] │  Cloud Nine C989M   [Top Layer | Fn Layer]      [● Connected · Ready]  [Diff: 2] [Discard] [Apply] │
├──────┼───────────────┬──────────────────────────────────────────────────────────────┤
│      │               │                                                              │
│ [P]  │  PROFILES     │         INTERACTIVE SPLIT ERGONOMIC KEYBOARD CANVAS          │
│      │  ───────────  │   ┌────┐  [Esc][F1..F5]     [F6..F12]  [Prt][Scr][Pau]       │
│ [⌨]  │  ▸ Default    │   │Sel │  [` 1 2 3 4 5 6]   [7 8 9 0 - = Bks] [Ins..][Num..] │
│      │    Hyprland   │   │Cpy │  [Tab Q W E R T]   [Y U I O P [ ] \] [Del..][7 8 9] │
│ [☀]  │    Gaming     │   │Pst │  [Cap A S D F G]   [H J K L ; ' Ent]        [4 5 6] │
│      │    Mac        │   │Cut │  [Shf Z X C V B]   [N M , . / Shift]   [↑]  [1 2 3] │
│ [◎]  │               │   │Fn☀ │  [Ctl Win Alt Spc] [Spc Alt Fn App Ctl][←↓→][0 . E] │
│      │  [+ New]      │   └────┘                                                     │
│ [⌖]  │  [Import]     ├──────────────────────────────────────────────────────────────┤
│      │  [Export]     │                                                              │
│      │               │              CONTEXTUAL INSPECTOR PANEL                      │
│ ───  │               │   (Changes per active tab: Layout Picker / Lighting Effects  │
│ [⚙]  │               │    + Color Wheel + Zones / Smart Wheel Dial / Probe / Sys)   │
└──────┴───────────────┴──────────────────────────────────────────────────────────────┘
```

### 3.4 View-by-View UX Specification

1. **Profiles (`[P]`) — Overview & Library**
   - Left drawer lists saved local profiles (`~/.config/c989m/profiles/*.toml`) with quick **Load into Workspace**, **Duplicate**, **Rename**, **Delete**, **Import (`.toml`/`.json`)**, and **Export (`.toml`/`.json`)**.
   - Main stage shows a clean read-at-a-glance overview mirroring ErgoFS's Profile screen: the visual keyboard (with overridden keys accented) above a compact **Smart Wheel 4-slot summary ring** and **Active Lighting summary pill**.

2. **Layout (`[⌨]`) — Top & Fn Keymap Editor**
   - Top segmented toggle switches `Top Layer` (Cyan accent) vs `Fn Layer` (Magenta accent).
   - Clicking any remappable key highlights it with a crisp cyan selection ring and populates the lower inspector:
     - **Selected Key Header:** `M1 · slot 17 (r0, c17) · Verified · Currently: F13` + quick buttons `[Reset to Default]` `[Disable / Blank]`
     - **Tabbed Key Palette:**
       - *Standard Keys:* Organized groups matching ErgoFS (`Character`, `Number`, `Function F1–F12`, `Extended F13–F24`, `Arrows`, `Modifiers`, `Navigation & Other`, `Numpad`) — plus **Modifier Chord checkboxes** (`Ctrl`, `Shift`, `Alt`, `Super` + L/R toggle) that combine with any clicked key!
       - *Mouse:* `Left`, `Right`, `Middle`, `Back`, `Forward`
       - *Media / Consumer:* `Play/Pause`, `Next`, `Prev`, `Stop`, `Mute`, `Vol +`, `Vol -`, `Media Player`, `Calculator`, plus custom 16-bit hex input (`0x0183`)
     - **Smart F13–F24 Hint Banner:** If the user assigns `F13`–`F24` while Linux diagnostics reports the HID-BPF patch is inactive, displays a clean inline amber banner: *"Linux requires the HID-BPF patch for F13–F24 → Open Setup Guide"*.
   - **Modified Keys Indicator:** Any key differing from firmware default gets a subtle corner legend; any key with *unsaved staged edits* gets a glowing magenta corner dot.

3. **Lighting (`[☀]`) — Global Effects & Per-Key RGB Painter**
   - Keyboard canvas switches to **Live LED Preview Mode**:
     - In `User define` (`0x80`): each keycap renders its exact per-key RGB color as an inner keycap glow + subtle outer halo; **click** paints a key with the active brush color, **click-and-drag** paints across multiple keys smoothly, **right-click** erases (sets key off `#000000`)!
     - In built-in effects (`0x01`–`0x13`): renders a clean static/color preview (or subtle rainbow gradient when `Full spectrum` is enabled) so the user immediately sees their color and brightness choices.
   - Lower inspector laid out in 3 clean columns (mirroring and refining ErgoFS):
     - **Col 1 — Effect Grid (2×10 pill buttons):** All 20 onboard modes (`Static` through `Single-off` + highlighted `User Define`).
     - **Col 2 — Color Picker:** Smooth custom HSV color wheel + 8 curated swatches + `#RRGGBB` hex input + `R`/`G`/`B` drag values + `Full spectrum` toggle.
     - **Col 3 — Zones & Function:**
       - `Brightness` segmented bar (`0` Off .. `6` Max) & `Speed` segmented bar (`0` Slow .. `9` Fast)
       - When `User Define` is active: **Lighting Zone quick-paint buttons** (`All`, `WASD`, `QWERDF`, `0–9`, `Numpad`, `Macros`, `Arrows`, `Invert`, `Clear`) that apply the active color (or clear) to that physical key group in one click!

4. **Smart Wheel (`[◎]`) — 4-Slot Dial Configurator**
   - Left/Center: Custom-drawn **Smart Wheel** metallic notched dial with 4 glowing radial indicator orbs (`1`–`4`) connected to function dropdowns (`Volume`, `Task Switcher`, `Vertical Scroll`, `Brightness`, plus `Mode 4` / `Mode 5`), matching ErgoFS's unmistakable radial layout!
   - Right: Shared HSV Color Wheel + swatches + Hex/R/G/B editor bound to the currently selected dial slot (`1`–`4`).

5. **Matrix Probe (`[⌖]`) — Built-In Visual LED Verifier**
   - Clean tool view for users who want to visually verify remaining `inferred` slots (like `NUMLOCK`, `KP_7`, `LEFT`, `DOWN`):
     - Displays current verification progress bar (`22 / 114 LEDs verified`)
     - Group selector (`Next 6 Uncertain`, `Macros`, `Nav`, `Numpad`, `Row 0..6`, or custom slot selection)
     - Shows the 6-color batch legend table (`RED`, `GREEN`, `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`)
     - **[Light Batch on Keyboard]** (automatically backs up `0x12` to `~/.cache/c989m/probe-restore-0x12.bin` first) and prominent **[Restore Original Lighting]** button!

6. **System (`[⚙]`) — Device, Backup/Restore, & Diagnostics**
   - **Device Card:** Connected hardware (`Cloud Nine C989M · 0c45:8006`), connection state (`Live HID` vs `Demo Mode`), toggle to switch between Live and Demo Mode, **[Reconnect / Re-read Device]**.
   - **Backup & Restore Card:**
     - **[Backup All 5 Tables...]** (native file dialog via `rfd` or clean path picker)
     - **[Restore from Backup...]** (runs strict validation first, opens a clear diff confirmation modal before flashing)
     - **[Reset Top Layer to Defaults]** / **[Reset Fn Layer to Defaults]** (stages defaults into working state so user still reviews diff before flashing!)
   - **Settings Table (`0x16`) Read-Only Inspector:** Shows current 64-byte `0x16` status/checksum (noting `Fn Momentary/Toggle` write support is planned for a minor release once hardware-verified).
   - **About & License:** App version, MIT license, link text to `PROTOCOL.md` & repo.

7. **Review & Apply Modal + Native Setup Checklist Modal**
   - **Review & Apply Modal:** Triggered by the top-bar **Apply** button. Lists every touched table (`[FLASH]` in magenta vs `[SKIP · unchanged]` in muted gray) with human-readable slot changes (e.g. `M1 (slot 17): f13 -> ctrl+shift+t`, `per_key: 6 LEDs changed`), a reminder of SPI flash write count (e.g. *"Will flash 1 of 5 tables"*), and **[Cancel]** / **[Flash to Keyboard]** with live chunk progress.
   - **Native Linux Setup Checklist Modal:** Opened by clicking the top-bar status pill (or F13–F24 warning banner). Renders 3 live diagnostic cards:
     1. **USB Device (`0c45:8006`)** — Green if enumerated, Red if unplugged.
     2. **Non-Root Access (`udev/70-c989m.rules`)** — Green if `if00` `hidraw` opens `O_RDWR`, Red with copyable install command if permission denied.
     3. **`F13`–`F24` Descriptor Patch (`udev-hid-bpf`)** — Green if `report_descriptor[60] == 0xff`, Amber with copyable install command if stock `0x65`.
     Includes one-click **[Copy]** per command and **[Re-check Environment]** button. Zero `sudo`, zero browser, zero WebKit.

---

## 4. Physical Split Keyboard Geometry Model

To ensure the interactive keyboard canvas looks genuinely sharp and faithfully reflects the C989M ErgoFS hardware (verified from the official screenshots + our 3 live hardware probe batches):

- **Coordinate Unit (`1u`):** Standard 1u keycap pitch = `1.0` logical unit (rendered dynamically from available canvas width, typically `38–48 px` per `1u`, with `3 px` inter-key gap and `5 px` corner radius).
- **Split Ergonomic Geometry:**
  - The keyboard is composed of **5 logical visual clusters** rendered on a unified subtle desk-mat frame:
    1. **Left Macro/Edit Column (`2 × 5` grid):** `Select All` (`90`), `M1` (`17`) | `Copy` (`18`), `M2` (`35`) | `Paste` (`36`), `M3` (`53`) | `Cut` (`54`), `M4` (`71`) | `LFn` (`72`, locked), `☀` (`None`, locked).
    2. **Left Main Half** (subtle ergonomic inward tilt / splay or clean angled split border matching ErgoFS): `Esc` + `F1–F5`, `` ` 1–6 ``, `Tab Q–T`, `Caps A–G`, `LShift Z–B`, `LCtrl LWin LAlt LSpace`.
    3. **Right Main Half** (symmetric split gap): `F6–F12`, `7–0 - = Bks`, `Y–P [ ] \`, `H–; ' Enter`, `N–/ RShift`, `RSpace RAlt RFn(locked) Menu RCtrl`.
    4. **Navigation & System Cluster:** `PrtSc ScrLk Pause`, `Ins Home PgUp`, `Del End PgDn`, inverted-T `↑ ← ↓ →`.
    5. **Numpad Cluster:** `Num / * -`, `7 8 9`, tall `2u` `+`, `4 5 6`, `1 2 3`, tall `2u` `Enter`, wide `2u` `0`, `.`.
- **Hit-Testing:** Because each `PhysicalKey` stores its exact `(x, y, w, h)` rect (and optional rotation transform), both click selection and drag-to-paint hit-testing operate directly on the same geometry table—zero drift between what is drawn and what is clickable!
- **Slot Honesty:** Every `PhysicalKey` binds to `slot: Option<u8>` referencing `c989m-core::keymap`. Keys whose LED or keymap slot is still `inferred` show a subtle tooltip note (*"Inferred slot — verify in Matrix Probe"*), while hardware-verified keys show a green verified badge.

---

## 5. Error Handling & Recovery Design

- **Unplugged Mid-Session:** If a HID read/write fails with disconnect/IO error, the worker transitions cleanly to *Disconnected* state, preserves the user's staged edits in memory (never silently wiping their work!), shows a non-destructive toast, and lets them reconnect and retry.
- **Checksum Abort:** If `04 02` disagrees before `04 f0`, `c989m-core` aborts commit and reports exact `dev_sum` vs `local_sum` in an error banner—flash remains untouched.
- **Corrupt Backup File:** Validation errors are displayed inline per table with exact byte offset / reason before any device communication occurs.
- **Window Close With Pending Edits:** If `device_diff.has_changes()`, prompt lightly or clearly warn in the status bar before discarding unsaved edits.
