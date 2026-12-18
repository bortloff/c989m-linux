# Cloud Nine C989M GUI — Requirements Specification

- **Project:** Cloud Nine C989M (ErgoFS) Native Linux Configurator (`c989m-core` + `c989m-gui`)
- **Repository:** `c989m-linux` (lives alongside the existing Python `c989mctl` CLI, HID-BPF patch, udev rules, and Hyprland Lua integration)
- **License:** MIT
- **Status:** Approved v1 (Phase 1 locked — open to revision if Design/Implementation surfaces new priorities)

---

## 1. Vision & Goals

Provide a polished, trustworthy, open-source native desktop configurator for the **Cloud Nine C989M (ErgoFS)** split ergonomic mechanical keyboard (`0c45:8006`, SONiX firmware `1.82.0.0`) so Linux users have a genuine alternative to the Windows-only ErgoFS software—without Electron bloat, browser-tab workarounds, GTK/Qt dependency hell, or a background daemon.

### Target Audience
- Everyday C989M owners on Linux who want a double-clickable desktop application to remap keys, paint per-key RGB, tune the Smart Wheel, and manage profiles visually.
- Power users who also use `c989mctl` (Python CLI) and expect 100% file interoperability for TOML/JSON profiles and `.bin` flash backups.
- Future contributors who want a clean, MIT-licensed Rust core (`c989m-core`) that keeps Windows and macOS ports straightforward without requiring v1 to shoulder cross-platform QA.

---

## 2. Repository & Scope Boundaries

| Component | Language / Stack | Role |
| :--- | :--- | :--- |
| `c989m/` + `c989mctl` | Python 3.11+ (stdlib only) | Existing CLI tool (unchanged; remains the official CLI). |
| `c989m-core` (Rust crate) | Rust + `hidapi` (abstracted transport) | SONiX wire protocol, strict table validation, physical keymap/LED matrix, TOML/JSON profile engine, diff-only planner, backup/restore, probe logic. |
| `c989m-gui` (Rust crate) | Rust + `egui` (`eframe`) | Standalone native GPU-rendered desktop application built directly on `c989m-core`. |
| `bpf/`, `udev/`, `hypr/`, `packaging/` | C (HID-BPF), udev, Lua, PKGBUILD | Existing OS & desktop integration assets. |

---

## 3. Functional Requirements

### FR-1: Device Connection & Offline Demo Mode
- **FR-1.1:** Automatically discover Cloud Nine C989M (`VID 0x0C45`, `PID 0x8006`, USB interface `00`) via native HID without requiring `sudo`.
- **FR-1.2:** Read all 5 onboard flash tables (`0x10` Top, `0x12` Lighting, `0x16` Settings, `0x24` Smart Wheel, `0x26` Fn) on connect and display live device state.
- **FR-1.3:** Support **Offline / Demo Mode** when no keyboard is attached (or via `--demo` / UI toggle), loading bundled baseline table images (`backups/*.bin` schema) so users and contributors can explore, design profiles, and export TOML/JSON safely without hardware.
- **FR-1.4:** Support manual **Reconnect / Refresh** without restarting the app.

### FR-2: Interactive Split Ergonomic Keyboard Canvas
- **FR-2.1:** Render an accurate, visually cohesive representation of the physical Cloud Nine C989M layout matching the official ErgoFS geometry:
  - Left 2×5 macro/edit cluster (`Select All`, `M1`, `Copy`, `M2`, `Paste`, `M3`, `Cut`, `M4`, `LFn`, `Backlight`)
  - Angled/split main alpha halves (`Esc` + `F1–F5` | `F6–F12`, split number/alpha rows, split `Left Space` / `Right Space`)
  - Navigation & system cluster (`PrtSc`, `ScrLk`, `Pause`, `Ins/Home/PgUp`, `Del/End/PgDn`, inverted-T arrows)
  - Full numpad (`Num`, `/`, `*`, `-`, `7–9`, tall `+`, `4–6`, `1–3`, tall `Enter`, wide `0`, `.`)
- **FR-2.2:** Clearly distinguish the 3 firmware-locked keys (`LFn`, `Backlight`, `RFn`) as non-remappable in Layout mode (mirroring ErgoFS's red lock indicators), while still allowing per-key LED inspection where applicable.
- **FR-2.3:** Display live contextual state directly on keycaps depending on the active view:
  - In **Layout / Keymap** view: show current binding label and highlight overridden keys vs firmware defaults.
  - In **Lighting** view: show live per-key RGB color glow on every keycap (and active global effect preview).
- **FR-2.4:** Show hover/selection details including physical key name, matrix slot index, row/col, and verification status (`verified` vs `inferred`).

### FR-3: Keymap Editor (`Top Layer` & `Fn Layer`)
- **FR-3.1:** Toggle cleanly between **Top Layer** (`0x10`/`0x11`) and **Fn Layer** (`0x26`/`0x27`).
- **FR-3.2:** Clicking any remappable key selects it and opens/focuses the organized key assignment palette covering all official ErgoFS categories **plus** Linux-native extensions:
  - `Character` (A–Z, punctuation), `Number` (0–9), `Arrows`, `Modifiers` (Left/Right Ctrl, Shift, Alt, Super/Win), `Other` (Enter, Esc, Tab, Backspace, Space, CapsLock, Nav/System keys), `Function` (`F1`–`F12` **and `F13`–`F24`**), `Numpad`
  - **Modifier Chords** (e.g. `Ctrl+Shift+X` via `02 <mod> <usage> 00`)
  - **Mouse Buttons** (`Left`, `Right`, `Middle`, `Back`, `Forward` via `01 01 <mask> 00`)
  - **Consumer Control / Media** (common presets like Play/Pause, Next, Prev, Stop, Mute, Vol+/-, Calculator, Media Player + custom 16-bit HID Page `0x0C` code)
  - **Disabled / Blank** (`05 03 00 00`) and **Reset to Firmware Default** (`00 00 00 00`)
- **FR-3.3:** Clearly surface an inline notice when a user assigns `F13`–`F24` if the Linux HID-BPF descriptor fixup is not currently detected on the host (linking directly to the in-app Setup Guide, FR-9).

### FR-4: Lighting & Per-Key RGB Editor
- **FR-4.1:** Support all **20 onboard effects** (`0x01`–`0x13` built-in effects + `0x80` `User define`), preserving each preset's independent 16-byte record.
- **FR-4.2:** Provide a polished color picker: interactive color wheel / HSV picker, quick color swatches, Hex (`#RRGGBB`) and `R`/`G`/`B` numeric inputs, and the `Full spectrum` (rainbow) toggle.
- **FR-4.3:** Provide `Brightness` (`0..6`, Dim → High) and `Speed` (`0..9`, Slow → Fast) controls matching the firmware's exact ranges.
- **FR-4.4:** In `User define` (per-key) mode, allow click and click-drag painting of individual keycaps with the selected color (or eraser / `Off`), plus **Lighting Zone quick-select presets** matching ErgoFS:
  - `All`, `WASD`, `QWERDF`, `0-9`, `Numpad`, `Macro keys`, `Arrow keys`, `Invert / Reverse`, and `Clear All`.

### FR-5: Smart Wheel Configurator
- **FR-5.1:** Display an interactive **Smart Wheel** diagram with 4 selectable slots (`1`–`4`) and radial ring-color indicators matching ErgoFS's visual clarity.
- **FR-5.2:** For each slot (`1`–`4`), allow editing:
  - Function (`Volume`, `Task Switcher`, `Vertical Scroll`, `Brightness`, plus advanced raw `4`/`5`)
  - Ring LED color via the same color wheel / swatches / Hex / RGB inputs.

### FR-6: Profiles, Diff Preview, & Explicit Diff-Only Apply
- **FR-6.1:** Provide a local **Profile Library** in the sidebar (stored under `${XDG_CONFIG_HOME:-~/.config}/c989m/profiles/`) with Create, Duplicate, Rename, Delete, Import, and Export actions.
- **FR-6.2:** Maintain **100% schema compatibility** with `c989mctl`'s declarative **TOML** and **JSON** profile formats (`examples/profile.toml`). A profile exported from `c989m-gui` must load and apply cleanly in `c989mctl`, and vice versa.
- **FR-6.3:** All edits in the UI operate on an in-memory **staged working copy** (never flashing SPI on individual key clicks or slider drags).
- **FR-6.4:** Display a clear **Pending Changes** indicator and a **Review & Apply** diff panel listing the exact tables (`top`, `lighting`, `settings`, `wheel`, `fn`) and human-readable slot/field changes that will be written.
- **FR-6.5:** Clicking **Apply** flashes **only tables whose bytes actually differ** from the keyboard's current state (diff-only flashing), with post-write read-back verification.
- **FR-6.6:** Provide **Discard / Revert** to reset staged edits back to the device's live state.

### FR-7: Backup & Strictly Validated Restore
- **FR-7.1:** One-click **Backup All Tables** dumping all 5 `.bin` files (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`) to a user-chosen directory, 100% byte-compatible with `c989mctl backup`.
- **FR-7.2:** **Restore from Backup** (directory or single `.bin` file) that runs strict pre-flight validation (sizes, `0xaa 0x55` tails, lighting preset/padding/per-key headers, wheel bounds), previews the exact diff, skips unchanged tables by default, and aborts with zero writes if any selected file is invalid.

### FR-8: Built-In Visual LED Slot Probe (Verification Tool)
- **FR-8.1:** Expose an optional **Matrix Probe** tool (in Tools / Settings) mirroring `c989mctl probe`: lights up to 6 `inferred` LED slots at a time in maximally distinct colors (`RED`, `GREEN`, `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`) after saving a recovery backup of `0x12`, with one-click **Restore Original Lighting**.
- **FR-8.2:** Clearly flag hardware-verified vs inferred slots so users can verify uncertain slots on their own unit and export a confirmation report.

### FR-9: Native In-App Linux Diagnostics & Setup Guide
- **FR-9.1:** Perform automatic, read-only host environment checks on Linux (never invoking `sudo`, never spawning a browser or WebKit window):
  1. **USB Enumeration:** Detects whether `0c45:8006` is present on USB/HID.
  2. **Non-Root `hidraw` Access:** Checks whether `if00` `/dev/hidraw*` is readable/writable (diagnoses missing `udev/70-c989m.rules` / `uaccess` ACL).
  3. **`F13`–`F24` HID-BPF Descriptor Patch:** Inspects `/sys/bus/hid/devices/*0C45:8006*/report_descriptor` (size `79`, byte `60 == 0xff` vs stock `0x65`).
- **FR-9.2:** Surface status via an unobtrusive top-bar status pill (e.g., `Connected · Ready`, `Setup Needed`, `Demo Mode`). Clicking it opens a clean, native in-app **Setup Guide** drawer/modal showing each check's live status, plain-English explanation, copy-pasteable shell commands with a one-click **Copy** button, and a **Re-check** button.

### FR-10: System & Device Info Panel
- **FR-10.1:** Display connected device identity (`Cloud Nine C989M / ErgoFS`, USB `0c45:8006`), app version, MIT license info, and safe actions (`Reset Top Layer to Defaults`, `Reset Fn Layer`, `Backup`, `Restore`).
- **FR-10.2:** *Settings table (`0x16`/`0x17`) — Fn Momentary/Toggle:* Until the exact byte offset/value in `settings_0x16.bin` is confirmed on hardware, display `0x16` status read-only (or behind a clearly labeled Advanced toggle) rather than guessing writes to unverified firmware bytes.

---

## 4. Safety & Protocol Guardrails (Non-Negotiable)

- **SR-1 (No Flash Overrun):** Hard-coded chunk counts per opcode (`0x10/0x11`: 10, `0x12/0x13`: 18, `0x16/0x17`: 1, `0x24/0x25`: 1, `0x26/0x27`: 10). `c989m-core` must refuse any payload whose length does not match `chunks * 64`.
- **SR-2 (Checksum Before Commit):** Every write transaction must verify `04 02` 16-bit LE byte-sum against local payload sum and abort **before** sending `04 f0` on any mismatch or NACK.
- **SR-3 (Strict Structural Validation):** Validate all `0xaa 0x55` tail markers, lighting mode records (`0..19` + chunk 17), zero padding (`320..511`, `1104..1151`), per-key `0x80` prefixes, and wheel function bounds (`0..5`) before writing.
- **SR-4 (SPI Flash Wear Protection):** Never auto-flash on slider drags, key clicks, startup, or focus events. Only flash on explicit user action (**Apply**, **Restore**, **Probe Light/Restore**), and only for tables whose bytes changed.
- **SR-5 (Session Serialization):** Serialize all HID I/O through a single device worker/mutex (and compatible with `flock` / single-handle ownership) so concurrent UI actions cannot interleave `04 18` sessions.
- **SR-6 (Zero Privilege Escalation):** Neither `c989m-core` nor `c989m-gui` ever executes `sudo`, `pkexec`, or writes to `/etc` or `~/.config/hypr`.

---

## 5. Non-Functional & Aesthetic Requirements

- **NFR-1 (Visual Craftsmanship):** Must look intentional, modern, and refined—never default unstyled `egui`. Custom dark hardware palette (matte charcoal surfaces, crisp subtle borders, refined accent color, clean sans + mono typography, tactile rounded keycaps with subtle bevel/elevation and realistic LED underglow).
- **NFR-2 (UI Responsiveness):** HID transfers take ~20 ms per 64-byte feature report (~0.5–1.0 s per full table). All USB I/O must run off the UI thread so animations, hover states, and progress feedback stay smooth with zero frame freezes.
- **NFR-3 (Single-Binary Simplicity):** Pure Rust + `egui` (`eframe`) desktop binary with no Electron, no WebKit, no GTK/Qt bindings, and no Python runtime requirement for GUI users.
- **NFR-4 (Cross-Platform Readiness):** Abstract USB HID behind a clean `DeviceTransport` trait in `c989m-core` (backed by `hidapi` or Linux `hidraw`) and isolate Linux-specific diagnostics (`udev` / `sysfs` BPF checks) behind `#[cfg(target_os = "linux")]` so Windows and macOS ports remain clean future additions without blocking v1.
- **NFR-5 (Verification & Parity):** Automated Rust test suite (`cargo test`) validating protocol packet state machine, checksum/abort handling, strict table validation, keymap/LED matrix parity with Python `c989m/keymap.py`, and bidirectional TOML/JSON profile round-trips against `examples/profile.toml` and `backups/*.bin`.

---

## 6. Explicit Non-Goals (Out of Scope for v1)

- **No background daemon or system tray app:** No host-intercepted text macros, Windows-style `05 02` app-launch triggers, automatic per-window profile switching, or live wallpaper/matugen sync loops. Linux users can bind `F13`–`F24` directly in their compositor/WM (e.g. `hypr/c989m.lua`), and anyone wanting a daemon can build on the MIT-licensed `c989m-core` crate.
- **No Rust CLI binary:** Python `c989mctl` remains the CLI.
- **No untested firmware opcodes:** No RAM-only live RGB (`04 f5`) animations or firmware flashing/update checks.
- **No Windows/macOS packaging or QA in v1:** Architecture keeps the door open; v1 ships and tests on Linux (Arch/CachyOS + Wayland/X11).

---

## 7. Resolved Decisions

1. **Application & Binary Name:** Binary `c989m-gui`, window title *Cloud Nine C989M*.
2. **Visual Direction:** Modernized ErgoFS dark charcoal surfaces with crisp contrast and signature cyan (`#22D3EE`) + Cloud Nine magenta (`#E040FB`) accents—clean, vibrant, and legible (no pitch-black goth mud).
3. **`Fn switch function` (`0x16` Momentary/Toggle):** Kept read-only in v1; deferred to a minor release once the exact firmware byte offset/value is confirmed on hardware.
