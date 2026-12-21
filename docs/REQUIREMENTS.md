# Cloud Nine C989M — Linux Configurator & Firmware Suite Requirements Specification

- **Project:** Cloud Nine C989M (ErgoFS) Native Linux Configurator & Firmware Suite (`c989mctl` + `c989m-core` + `c989m-gui`)
- **Repository:** `c989m-linux` (Python `c989mctl` CLI, Rust `c989m-core`/`c989m-gui`, HID-BPF patch, udev rules, and Hyprland Lua integration)
- **License:** MIT
- **Status:** Approved v1.1 — Living Specification (folds in `SN32F248B` Firmware Inspection, Update & BootROM Recovery across CLI, Core, GUI & udev)

---

## 1. Vision & Goals

Provide a complete, trustworthy, open-source native Linux configuration and firmware suite for the **Cloud Nine C989M (ErgoFS)** split ergonomic mechanical keyboard (`0c45:8006` runtime / `0c45:7040` SONiX `SN32F248B` Mask-ROM ISP recovery, firmware `1.82` / `1.82.0.0`) so Linux users have a full replacement for both the Windows-only **ErgoFS** configurator and the Windows-only **`C989_FW_Upgrade_V*.exe`** updater—without Electron bloat, browser-tab workarounds, Wine/VM detours, GTK/Qt dependency hell, or a background daemon.

### Target Audience
- Everyday C989M owners on Linux who want a double-clickable desktop application (`c989m-gui`) to remap keys, paint per-key RGB, tune the Smart Wheel, manage profiles visually, and safely inspect, update, or recover keyboard firmware without losing their customizations.
- Power users who rely on `c989mctl` (Python CLI) for scriptable configuration, firmware inspection/updates, and Hyprland hooks, expecting 100% file interoperability for TOML/JSON profiles and `.bin` internal NOR flash backups.
- Future contributors who want a clean, MIT-licensed Rust core (`c989m-core`) that keeps Windows and macOS ports straightforward without requiring v1 to shoulder cross-platform QA.

### Single-Unit Hardware Notice (*Works On My Machine / YMMV*)
All runtime protocol opcodes (`04 18`, `04 05`, `04 10`–`04 27`, `04 02`, `04 f0`), internal NOR flash offsets (`0x9000..0xA6BF`), 114-key 18-column matrix coordinates, HID-BPF descriptor fixups, and `SN32F248B` Mask-ROM ISP sequences were reverse-engineered and proven on a **single retail Cloud Nine C989M unit** (`0c45:8006`, firmware `1.82.0.0`). Other production batches, hardware revisions, or sibling PIDs (`0c45:8009`) have not been hardware-tested by the author. Strict pre-flight safety gates (`SR-1`–`SR-11`) guard every flash write, and the built-in **6-Color LED Hardware Tester** (`FR-8`) remains available so any owner can sanity-check their unit before or after customization.

---

## 2. Repository & Scope Boundaries

| Component | Language / Stack | Role |
| :--- | :--- | :--- |
| `c989m/` + `c989mctl` | Python 3.11+ (stdlib only) | Official zero-dependency CLI tool covering runtime configuration (`status`, `rgb`, `perkey`, `wheel`, `remap`, `keys`, `profile`, `backup`, `restore`, `probe`) **plus** firmware version query, offline PE32/HEX/BIN inspection, firmware update with automatic 5-table preservation, and `0c45:7040` BootROM recovery (`firmware {version,inspect,update}`). |
| `c989m-core` (Rust crate) | Rust + `hidapi` + audited pure-Rust parsers (`object`, `zip`, `ihex`, `sha2`) | SONiX `SN32F248B` runtime (`04 18`/`04 05`) & Mask-ROM ISP wire protocols, in-memory PE32 `.rsrc` ZIP / Intel HEX (`0x00` gap fill) / 64 KiB BIN parser & structural validator, strict table validation, 114-key 18-column physical keymap & LED matrix, TOML/JSON profile engine, diff-only planner, backup/restore, 6-color LED Hardware Tester, and atomic ISP update/recovery pipeline. |
| `c989m-gui` (Rust crate) | Rust + `egui` (`eframe`) | Standalone native GPU-rendered desktop application built directly on `c989m-core`, including the **System → Firmware Update & Recovery** workflow and Linux Setup Checklist. |
| `bpf/`, `udev/`, `hypr/`, `packaging/` | C (HID-BPF), udev, Lua, PKGBUILD | OS & desktop integration assets (`udev/70-c989m.rules` granting non-root `uaccess` to `if00` for both runtime `0c45:8006` and Mask-ROM ISP `0c45:7040`). |

---

## 3. Functional Requirements

### FR-1: Device Connection, Recovery Detection & Offline Demo Mode
- **FR-1.1:** Automatically discover Cloud Nine C989M in **both** normal runtime mode (`VID 0x0C45`, `PID 0x8006`, USB interface `00`, 64-byte Feature Report ID `0x00`) **and** cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery mode (`VID 0x0C45`, `PID 0x7040`, USB interface `00`, 64-byte Feature Report ID `0x00`) via native HID without requiring `sudo`.
- **FR-1.2:** When connected in runtime mode (`0c45:8006`), read the live firmware version (`04 05` / `bcdDevice`) and all 5 onboard internal NOR flash user tables (`0x10` Top, `0x12` Lighting, `0x16` Settings, `0x24` Smart Wheel, `0x26` Fn) on connect and display live device state. When connected in cold-boot Mask-ROM recovery mode (`0c45:7040`), skip runtime `04 18` table reads, surface a clear **ISP Recovery Mode (`0c45:7040`)** banner/state, and focus the **System → Firmware Update & Recovery** workflow.
- **FR-1.3:** Support **Offline / Demo Mode** when no keyboard is attached (or via `--demo` / UI toggle), loading bundled baseline table images (`backups/*.bin` schema) so users and contributors can explore, design profiles, inspect firmware files offline, and export TOML/JSON safely without hardware.
- **FR-1.4:** Support manual **Reconnect / Refresh** without restarting the app.

### FR-2: Interactive Split Ergonomic Keyboard Canvas
- **FR-2.1:** Render an accurate, visually cohesive representation of the physical Cloud Nine C989M layout matching the official ErgoFS geometry:
  - Left 2×5 macro/edit cluster (`Select All`, `M1`, `Copy`, `M2`, `Paste`, `M3`, `Cut`, `M4`, `LFn`, `Backlight`)
  - Angled/split main alpha halves (`Esc` + `F1–F5` | `F6–F12`, split number/alpha rows, split `Left Space` / `Right Space`)
  - Navigation & system cluster (`PrtSc`, `ScrLk`, `Pause`, `Ins/Home/PgUp`, `Del/End/PgDn`, inverted-T arrows)
  - Full numpad (`Num`, `/`, `*`, `-`, `7–9`, tall `+`, `4–6`, `1–3`, tall `Enter`, wide `0`, `.`)
- **FR-2.2:** Clearly distinguish the 3 firmware-locked keys (`LFn`, `Backlight`, `RFn`) as non-remappable in Layout mode (mirroring ErgoFS's red lock indicators), while still allowing per-key LED painting and inspection where applicable.
- **FR-2.3:** Display live contextual state directly on keycaps depending on the active view:
  - In **Layout / Keymap** view: show current binding label and highlight overridden keys vs firmware defaults.
  - In **Lighting** view: show live per-key RGB color glow on every keycap (and active global effect preview).
- **FR-2.4:** Show hover/selection details including physical key name, matrix slot index, row/col, logical section, and active key binding or LED color across all 114 physical keys in the 18-column matrix.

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
  - All 6 hardware-verified functions (`0` = `Volume`, `1` = `Task Switcher`, `2` = `Vertical Scroll`, `3` = `Display Brightness`, `4` = `Horizontal Scroll` / `hscroll`, `5` = `Keyboard Backlight` / `backlight`)
  - Ring LED color via the same color wheel / swatches / Hex / RGB inputs.

### FR-6: Profiles, Diff Preview, & Explicit Diff-Only Apply
- **FR-6.1:** Provide a local **Profile Library** in the sidebar (stored under `${XDG_CONFIG_HOME:-~/.config}/c989m/profiles/`) with Create, Duplicate, Rename, Delete, Import, and Export actions.
- **FR-6.2:** Maintain **100% schema compatibility** with `c989mctl`'s declarative **TOML** and **JSON** profile formats (`examples/profile.toml`). A profile exported from `c989m-gui` must load and apply cleanly in `c989mctl`, and vice versa.
- **FR-6.3:** All edits in the UI operate on an in-memory **staged working copy** (never programming internal MCU NOR flash on individual key clicks or slider drags).
- **FR-6.4:** Display a clear **Pending Changes** indicator and a **Review & Apply** diff modal listing the exact tables (`top`, `lighting`, `settings`, `wheel`, `fn`) and human-readable slot/field changes that will be written. Power users may optionally bypass the confirmation modal for routine table writes (*Skip this dialog next time* in the modal, or *Confirm before flashing* in **System**, persisted in `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml` as `skip_apply_confirm`).
- **FR-6.5:** Clicking **Apply** programs **only tables whose bytes actually differ** from the keyboard's current state (diff-only flashing to minimize internal NOR flash wear), keeping all hardware safety gates (`SR-1`–`SR-6`) and post-write read-back verification active regardless of `skip_apply_confirm`.
- **FR-6.6:** Provide **Discard / Revert** to reset staged edits back to the device's live state.

### FR-7: Backup & Strictly Validated Restore
- **FR-7.1:** One-click **Backup All Tables** dumping all 5 `.bin` files (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`) to a user-chosen directory, 100% byte-compatible with `c989mctl backup`.
- **FR-7.2:** **Restore from Backup** (directory or single `.bin` file) that runs strict pre-flight validation (sizes, `0xaa 0x55` tails, lighting preset/padding/per-key headers, wheel bounds), previews the exact diff, skips unchanged tables by default, and aborts with zero writes if any selected file is invalid.

### FR-8: Built-In 6-Color LED Hardware Tester
- **FR-8.1:** Expose a built-in **6-Color LED Hardware Tester** (**LED Tester** view in `c989m-gui`, mirroring `c989mctl probe`): lights batches of up to 6 physical LED slots across the 114 physical keys (grouped by `Macros`, `Nav`, `Numpad`, `Bottom`, `Row 0`–`Row 6`, and `All`) in maximally distinct colors (`RED`, `GREEN`, `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`) after saving an automatic recovery backup of `0x12` (`~/.cache/c989m/probe-restore-0x12.bin`), with one-click **Restore Original Lighting**.
- **FR-8.2:** Keep the tester focused cleanly on physical LED and matrix sanity-checking so any C989M owner can test their unit non-destructively, without per-slot `Verified`/`Inferred` scaffolding or confirmation-report bookkeeping.

### FR-9: Native In-App Linux Diagnostics & Setup Guide
- **FR-9.1:** Perform automatic, read-only host environment checks on Linux (never invoking `sudo`, never spawning a browser or WebKit window):
  1. **USB Enumeration (Runtime & BootROM):** Detects whether runtime `0c45:8006` or cold-boot SONiX Mask-ROM ISP `0c45:7040` is present on USB/HID.
  2. **Non-Root `hidraw` & BootROM `udev` Access:** Checks whether the active `if00` `/dev/hidraw*` node (for `0c45:8006` or `0c45:7040`) is readable/writable without root and verifies that `/etc/udev/rules.d/70-c989m.rules` matches **both** runtime `0c45:8006` and Mask-ROM ISP `0c45:7040` (`bInterfaceNumber=="00"`, `TAG+="uaccess"`), aligned with `udev/70-c989m.rules`.
  3. **`F13`–`F24` HID-BPF Descriptor Patch:** Inspects `/sys/bus/hid/devices/*0C45:8006*/report_descriptor` (size `79`, byte `60 == 0xff` vs stock `0x65`).
- **FR-9.2:** Surface status via an unobtrusive top-bar status pill (e.g., `Connected · v1.82`, `ISP Recovery · 0c45:7040`, `Setup Needed`, `Demo Mode`). Clicking it opens a clean, native in-app **Setup Guide** modal showing each check's live status, plain-English explanation, copy-pasteable shell commands with a one-click **Copy** button, and a **Re-check** button.

### FR-10: System & Device Info Panel
- **FR-10.1:** Display connected device identity (`Cloud Nine C989M / ErgoFS`, MCU `SONiX SN32F248B`, USB `0c45:8006` runtime or `0c45:7040` Mask-ROM ISP), **live onboard firmware version** (e.g. `1.82` / BCD `0x0182`, queried via runtime read opcode `04 05` `0x9008..0x9009` and/or USB `bcdDevice`), app version, MIT license info, *Confirm before flashing* preference toggle, and safe configuration actions (`Reset Top Layer to Defaults`, `Reset Fn Layer`, `Backup`, `Restore`).
- **FR-10.2:** *Settings table (`0x16`/`0x17`) — Fn Momentary/Toggle:* Until the exact byte offset/value in `settings_0x16.bin` is confirmed on hardware, display `0x16` status read-only (or behind a clearly labeled Advanced toggle) rather than guessing writes to unverified firmware bytes.

### FR-11: Firmware Inspection, Update & BootROM Recovery
- **FR-11.1 (Direct Multi-Format Firmware Ingestion, Zero Bundled Blobs):**
  - Directly ingest user-supplied official Windows updater executables `C989_FW_Upgrade_V*.exe` **in memory** (`PE32` `.rsrc` `RT_RCDATA/4011` unencrypted PKZIP → `Settings\UISettings.ini` + `Settings\FWFiles\SN32F240B_32.hex` decoded with **`0x00` gap fill** to `65,536 B`, requiring zero `wine`, `7z`, or `wrestool` external tools), alongside standalone Intel HEX (`.hex`, `0x00` gap fill) and raw `64 KiB` (`.bin`, `65,536 B`) firmware images.
  - Zero proprietary vendor `.exe`, `.hex`, or firmware `.bin` files are tracked or redistributed in the repository (`.gitignore` excludes `*.exe` and `*.hex`).
- **FR-11.2 (Offline Firmware Inspector & Pre-Flight Preview):**
  - Provide an offline inspector (`c989mctl firmware inspect <FILE>` and GUI pre-flight preview) performing **zero USB I/O**, reporting: container format & source member, target MCU (`SONiX SN32F248B` / `SN32F240B`), embedded BCD firmware version (cross-checked at USB descriptor `0x5EFE..0x5EFF` and `0x05` Device Info `0x9008..0x9009`, e.g. `1.82`), `0x00`-filled 64 KiB SHA-256 digest, 16-bit LE **halfword** ISP checksum (`sum(uint16_le) & 0xFFFF`, e.g. `0x7855` for `v1.82`), ARMv6-M vector table validity (`Initial_SP` & Thumb `Reset_Handler`), C989 OEM Enter-ISP magic presence (`AA 42 89 5A FF 71 62 CC`), factory config table `aa 55` markers, and `CS1` security footer (`55 55 AA AA` at `0xFFFC..0xFFFF`).
- **FR-11.3 (Default Automatic Configuration Preservation):**
  - Because `SN32F248B` ISP flashing erases all `64 KiB` of internal NOR flash and writes factory defaults across `0x9080..0xA6BF`, updating from runtime (`0c45:8006`) must preserve user customizations by default:
    1. Pre-flight read, strictly validate, and atomically `fsync`-persist all 5 user tables (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`) to a timestamped XDG state/cache directory (`${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/`) **before** sending `AA 42 89 5A FF 71 62 CC`.
    2. Flash the **unmodified** 64 KiB vendor firmware image via the 6-step `SN32F248B` Mask-ROM ISP state machine (hot-ISP entry `bx 0x1FFF0301` in-place on `if00`, `0x01` handshake, `0x03` `CodeOption` + `CS1`, `0x05` erase/arm `1,024` pages, `1,024 × 64 B` raw chunks with `>= 8 ms` pacing, `GET_REPORT` 16-bit LE halfword checksum gate, `0x07` reboot).
    3. Poll for `0c45:8006` USB re-enumeration after reboot, verify the live firmware version (`bcdDevice` / `04 05`), and automatically restore all 5 backed-up tables via validated `04 18` write + `04 02` verify + `04 f0` commit + read-back verification.
    4. Support an explicit opt-in `--factory-defaults` CLI flag / GUI checkbox (*Reset configuration to factory defaults — skip post-update config restore*) that still writes the pre-flight safety backup to disk before flashing, but leaves factory defaults active after reboot.
- **FR-11.4 (Cold-Boot Mask-ROM Recovery — `0c45:7040`):**
  - Detect a board enumerated in cold-boot SONiX Mask-ROM ISP mode (`0c45:7040`), flash a validated 64 KiB image directly starting at ISP Step 1 (`0x01`, skipping runtime table backup and the `AA 42 89 5A...` trigger), wait for `0c45:8006` re-enumeration and version verification after `0x07` reboot, and optionally restore a user-selected backup directory (`--restore-from <DIR>` in CLI / optional backup directory picker in GUI).
- **FR-11.5 (CLI & GUI Firmware Workflows):**
  - **CLI (`c989mctl`):**
    - `c989mctl status` displays the live firmware version (e.g. `1.82`) in runtime mode, or clearly reports `0c45:7040` Mask-ROM ISP recovery mode when applicable.
    - `c989mctl firmware version` prints live firmware version metadata (`04 05` Device Info + USB `bcdDevice`).
    - `c989mctl firmware inspect <FILE>` inspects and validates `.exe` / `.hex` / `.bin` images completely offline (`--json` supported).
    - `c989mctl firmware update <FILE>` runs the full guarded update or `0c45:7040` recovery flow, supporting `--dry-run` (runs full image + live device/backup pre-flight validation with zero ISP commands), `--factory-defaults`, `--restore-from <DIR>`, `--allow-custom-firmware`, and `--yes`.
  - **Native GUI (`c989m-gui`):**
    - **System** tab includes a **Firmware Update & Recovery** card with `.exe`/`.hex`/`.bin` file picker, offline pre-flight inspection summary (version, SHA-256, `0x7855`-style halfword checksum, validation checklist), configuration-preservation toggle (or optional backup restore picker in `0c45:7040` recovery mode), an **always-on multi-step confirmation modal** (never bypassed by `skip_apply_confirm`), a live phase & `1,024`-chunk progress bar during background flashing, and a safe **Demo Mode preview/guard** (allowing full offline file inspection in Demo Mode while blocking hardware ISP writes when no device is connected).

---

## 4. Safety & Protocol Guardrails (Non-Negotiable)

- **SR-1 (No Internal NOR Flash Overrun):** Hard-coded chunk counts per runtime opcode (`0x05` RO: 2, `0x10/0x11`: 10, `0x12/0x13`: 18, `0x16/0x17`: 1, `0x24/0x25`: 1, `0x26/0x27`: 10). Because Cortex-M0 firmware at `0x3AD0` lacks an upper chunk-count check on `0x27` (`Fn` write at `0xA440..0xA6BF`, immediately below M0 code at `0xA6C0`), `c989mctl` and `c989m-core` must refuse any payload whose length does not match `chunks * 64`.
- **SR-2 (Checksum Before Runtime Commit):** Every runtime table write transaction must verify `04 02` 16-bit LE byte-sum against the local payload sum and abort **before** sending `04 f0` on any mismatch or NACK.
- **SR-3 (Strict Table Structural Validation):** Validate all `0xaa 0x55` tail markers, lighting mode records (`0..19` + chunk 17), zero padding (`320..511`, `1104..1151`), per-key `0x80` prefixes, and wheel function bounds (`0..5`) before writing.
- **SR-4 (Internal NOR Flash Wear Protection):** Never auto-flash on slider drags, key clicks, startup, or focus events. Only program flash on explicit user action (**Apply**, **Restore**, **Probe Light/Restore**, **Firmware Update**), and for runtime config updates only write tables whose bytes changed.
- **SR-5 (Session Serialization):** Serialize all HID I/O through a single device worker/mutex and cross-process file lock so concurrent UI or CLI actions cannot interleave `04 18` sessions.
- **SR-6 (Zero Privilege Escalation):** None of `c989mctl`, `c989m-core`, or `c989m-gui` ever executes `sudo`, `pkexec`, or writes to `/etc` or `~/.config/hypr`.
- **SR-7 (Strict 64 KiB Firmware Image Structural & Authenticity Validation):** Before opening an ISP session or sending `AA 42 89 5A...`, validate the decoded firmware image in memory and abort on any failure:
  1. Exact `65,536` bytes (`64 KiB`) decoded with **`0x00` gap fill** (never `0xFF`).
  2. Valid ARMv6-M vector table at `0x0000..0x0007`: word-aligned `Initial_SP` within `SN32F248B` 8 KiB SRAM (`0x20000100..=0x20002000`) and odd Thumb `Reset_Handler` address within code space (`0x000000C1..0x0000FFFB`, bit `0 == 1`).
  3. Embedded USB Device Descriptor matching Cloud Nine C989M (`VID 0x0C45`, `PID 0x8006` or `0x8009`).
  4. Embedded C989 OEM Enter-ISP magic literal `AA 42 89 5A FF 71 62 CC` present in firmware code (preventing accidental permanent lockout of future software-triggered ISP updates).
  5. Valid `0xaa 0x55` factory table tail markers at internal flash config offsets (`0x90BE`, `0x933E`, `0x978E`, `0xA3FE`, `0xA43E`, `0xA6BE`) unless `--allow-custom-firmware` is explicitly requested.
  6. Exact SONiX `CS1` Code Security option word at `0xFFFC..0xFFFF == 55 55 AA AA` (`0xAAAA5555` LE).
- **SR-8 (Dual Anti-Cross-Flash Hardware Handshake):**
  1. From runtime (`0c45:8006`), transmit **only** the C989 OEM Enter-ISP magic (`AA 42 89 5A FF 71 62 CC`) — never SONiX's generic `AA 55 A5 5A FF 00 33 CC` — so non-C989 `0c45:8006` SONiX keyboards ignore the trigger and fail Step 1 harmlessly before any erase.
  2. In Mask-ROM ISP Step 1 (`0x01`), require exact header echo `01 AA 55 00`, BootROM ACK `0xFAFAFAFA` (`FA FA FA FA`), `SN32F248B`/`SN32F240B` Chip/ROM ID `0x00000320` (`20 03 00 00`), and Code Security halfword `sec != 0xAA55` (`!= 55 AA`) **before** sending `0x03` or `0x05` (mass erase), preserving `CodeOption` low 16 bits (`rx[12..13]`) verbatim into `0x03` alongside `0x5A5A` (`CS1`).
- **SR-9 (Mandatory `fsync`-Persisted 5-Table Backup Before ISP Entry):** When starting an update from runtime (`0c45:8006`), all 5 user tables (`0x10`, `0x12`, `0x16`, `0x24`, `0x26`) must be read, structurally validated, written to disk, and `fsync`-flushed **before** transmitting `AA 42 89 5A FF 71 62 CC`. If any read, validation, or disk flush fails, abort immediately with zero ISP traffic.
- **SR-10 (Pre-Reboot Mask-ROM Halfword Checksum Gate):** After writing all `1,024 × 64 B` firmware chunks (`>= 8 ms` pacing per chunk), read the Mask-ROM completion Feature Report and verify `uint16_le(rx[8..9]) == (sum(uint16_le(fw)) & 0xFFFF)` **before** sending `0x07` (Reboot). On any checksum mismatch or transfer failure, **abort without sending `0x07`** so the MCU remains live in Mask-ROM ISP mode for immediate retry rather than resetting into corrupt flash.
- **SR-11 (Exclusive `c989mctl.lock`, Signal Deferral & Full UI Lock Across ISP):** Hold the exclusive cross-process `flock` (`c989mctl.lock`) across the entire backup → Enter-ISP → erase/program → verify → reboot → restore transaction so background Hyprland mode hooks (`hypr/c989m-hook.sh`) or concurrent CLI/GUI instances cannot interleave packets mid-flash. Defer `SIGINT`/`SIGTERM` in CLI and disable window close / concurrent UI actions in GUI throughout the critical erase-to-verify phase (`0x05` through Step 5 checksum verification).

---

## 5. Non-Functional & Aesthetic Requirements

- **NFR-1 (Visual Craftsmanship):** Must look intentional, modern, and refined—never default unstyled `egui`. Custom dark hardware palette (matte charcoal surfaces, crisp subtle borders, refined accent color, clean sans + mono typography, tactile rounded keycaps with subtle bevel/elevation and realistic LED underglow).
- **NFR-2 (UI Responsiveness):** HID transfers take ~20 ms per runtime report (~0.5–1.0 s per table) and ~9–12 s for a full `1,024`-chunk ISP flash + re-enumeration + 5-table restore. All USB I/O must run off the UI thread so animations, hover states, and real-time ISP chunk progress bars stay smooth with zero frame freezes.
- **NFR-3 (Single-Binary Simplicity & Audited Pure-Rust Parsers):** Pure Rust + `egui` (`eframe`) desktop binary (`c989m-gui`) with no Electron, no WebKit, no GTK/Qt bindings, no OpenSSL/C container parsers, no `wine`/`7z` subprocesses, and no Python runtime requirement for GUI users (`c989m-core` uses `#![forbid(unsafe_code)]`-friendly pure-Rust `object`, `zip`, `ihex`, and `sha2` crates rather than hand-rolled crypto or binary format parsers); pure Python 3.11+ stdlib (`struct`/`zipfile`/`zlib`/`hashlib`) for `c989mctl` with zero external PyPI packages.
- **NFR-4 (Cross-Platform Readiness):** Abstract USB HID behind a clean `DeviceTransport` trait in `c989m-core` (backed by `hidapi` / Linux `hidraw`) and isolate Linux-specific diagnostics (`udev` / `sysfs` BPF checks) behind `#[cfg(target_os = "linux")]` so Windows and macOS ports remain clean future additions without blocking Linux shipping.
- **NFR-5 (Verification & Parity):** Automated Python (`pytest` / unittest) and Rust (`cargo test`) suites validating runtime & Mask-ROM ISP state machines, `0x00` gap-fill Intel HEX & PE32 `.rsrc` ZIP parsing, 16-bit LE halfword checksum (`0x7855` vs `0xFF`-fill `0x6B87` trap), `SR-7`–`SR-11` abort paths (including pre-`0x07` checksum mismatch hold-in-BootROM), strict table validation, 114-key physical keymap/LED matrix parity, and bidirectional TOML/JSON profile round-trips, paired with a post-mortem dependency tree and `unsafe` surface audit.

---

## 6. Explicit Non-Goals (Out of Scope)

- **No background daemon or system tray app:** No host-intercepted text macros, Windows-style `05 02` app-launch triggers, automatic per-window profile switching, or live wallpaper/matugen sync loops. Linux users can bind `F13`–`F24` directly in their compositor/WM (e.g. `hypr/c989m.lua`), and anyone wanting a daemon can build on the MIT-licensed `c989m-core` crate.
- **No duplicate Rust CLI binary or extra CLI/desktop chrome:** Python `c989mctl` and Rust `c989m-gui` remain standalone independent implementations (sharing declarative file formats and `c989mctl.lock` `flock` serialization without calling each other). Shell completion generators and custom desktop icon assets are intentionally omitted in favor of standard `--help` and freedesktop `Icon=input-keyboard`.
- **No onboard macro editor (`0x14`/`0x15`) or writable `settings_0x16.bin` (`0x17`):** The `3,136 B` onboard hardware macro region (`0x97C0..0xA3FF`) is left untouched in favor of `F13`–`F24` compositor/DE bindings, and `settings_0x16.bin` (such as `Fn` momentary/toggle flags) is intentionally kept read-only (backed up, validated, restored, and viewable in hex).
- **No custom firmware modification tools, cloud auto-downloader, or redistribution of proprietary vendor firmware binaries:** Firmware inspection, update, and `0c45:7040` BootROM recovery from **user-supplied** files (`.exe`, `.hex`, `.bin`) are fully in scope, whereas custom firmware patching utilities, background internet update polling, and committing/redistributing copyrighted Cloud Nine / SONiX firmware blobs in this MIT repository remain explicit non-goals. *(Author note: If Cloud Nine ever reaches out with their blessing, redistribution permission, and a durable, authenticated endpoint, adding online update checks would be straightforward to implement on top of the existing inspector and ISP pipeline.)*
- **No untested runtime RAM-only RGB animation opcodes:** No continuous high-FPS host streaming via `04 f5`.
- **Opinionated Linux, Wayland-first & English/ASCII defaults (no Windows/macOS packaging or QA):** Primary shipping and live hardware verification target Linux Wayland (`--features x11` is opt-in at compile time, and bundled fonts are subsetted to English + UI symbols via `rust/assets/fonts/subset-fonts.sh`). *(Author note: Leaving Windows and macOS out of scope reflects practical reasons rather than a lack of build hardware or hostility to other platforms — the author's deep expertise and freedom to verify live hardware is on Linux, combined with the out-of-pocket cost of Windows Authenticode and Apple Developer code-signing certificates. Keeping the codebase MIT-licensed with a clean `DeviceTransport` boundary intentionally leaves the door open for contributors on those platforms while ensuring every hard-won C989M hardware discovery is preserved for all owners.)*

---

## 7. Resolved Decisions

1. **Application & Binary Name:** GUI binary `c989m-gui` (window title *Cloud Nine C989M*), CLI binary `c989mctl`.
2. **Visual Direction:** Modernized ErgoFS dark charcoal surfaces with crisp contrast and signature cyan (`#22D3EE`) + Cloud Nine magenta (`#E040FB`) accents—clean, vibrant, and legible (no pitch-black goth mud).
3. **`Fn switch function` (`0x16` Momentary/Toggle):** Kept read-only until the exact firmware byte offset/value in `settings_0x16.bin` is confirmed on hardware.
4. **Direct In-Memory `.exe` Ingestion with Audited Pure-Rust Crates & Git Hygiene:** Never commit proprietary vendor `.exe` or `.hex` files to the repository (`.gitignore` excludes `*.exe` and `*.hex`). Both `c989mctl` (Python 3.11+ stdlib `struct`/`zipfile`/`hashlib`) and `c989m-core` (battle-tested pure-Rust crates `object`, `zip`, `ihex`, and `sha2` — zero OpenSSL, zero C dependencies, zero hand-rolled crypto or container parsers) extract `RT_RCDATA/4011` → `SN32F240B_32.hex` directly in memory with `0x00` gap fill.
5. **Flash Unmodified Vendor Image + Pre-Backup / Post-Restore:** Rather than patching user tables (`0x9080..0xA6BF`) into the 64 KiB image buffer prior to ISP flashing, always program the unmodified vendor firmware image (preserving its canonical `0x7855` halfword checksum and factory table layout) after an `fsync`-persisted 5-table backup, then restore all 5 user tables via standard validated `04 18` runtime sessions after `0c45:8006` re-enumerates (unless `--factory-defaults` is explicitly requested).
6. **Always-On Firmware Update Confirmation:** While power users can opt into `skip_apply_confirm` for routine keymap/lighting `Apply` writes, **Firmware Update & Recovery** always requires explicit interactive confirmation in `c989m-gui` (and explicit `c989mctl firmware update` confirmation or `--yes` in CLI).
7. **Clean Matrix Data Model + Single-Unit Hardware Notice (*YMMV*):** Drop development-era per-slot `VerificationStatus` (`Verified` / `Inferred` / `Corroborated`), provenance note strings, and `--status` filters across `c989m-core`, `c989m-gui`, and `c989mctl` (`SlotInfo` becomes simply `(slot, name, row, col, section, aliases)` across the 114 physical keys, and `probe` is simply the **6-Color LED Hardware Tester**). Replace per-slot bookkeeping with a clear **Single-Unit Hardware Notice (*Works On My Machine / YMMV*)** in documentation and concise comments on hardware-touching constants/modules (`protocol`, `firmware`, `keymap`, `layout`, `bpf/`, `udev/`).
