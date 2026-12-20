# Cloud Nine C989M — Architecture & UX Design

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → **DESIGN.md** → [IMPLEMENTATION.md](IMPLEMENTATION.md) → [TASKS.md](TASKS.md)
- **Status:** Approved v1.1 — Living Design (syncs v1 shipped reality + folds in `SN32F248B` Firmware Inspection, Update & `0c45:7040` BootROM Recovery across `c989m-core`, `c989m-gui` & `c989mctl`)
- **License:** MIT

---

## 1. High-Level Architecture

The Rust workspace lives at `rust/` inside `c989m-linux`, keeping the zero-dependency Python CLI (`c989m/`, `c989mctl`), OS integration assets (`bpf/`, `udev/`), and Hyprland Lua drop-in (`hypr/`) cleanly intact and 100% file- and lock-compatible. **`c989m-gui` (Rust) and `c989mctl` (Python) are 100% standalone, independent native implementations with zero runtime or build dependency on each other:** neither ever shells out to or imports the other; GUI users do not need Python installed, and CLI users do not need a Rust toolchain or GUI binary installed.

```
c989m-linux/
├── c989m/                 # Zero-dependency Python 3.11+ CLI package (incl. c989m/firmware.py)
├── backups/               # Shared baseline .bin dumps (also used as Demo Mode & test fixtures)
├── examples/              # Shared declarative TOML/JSON profiles
├── udev/                  # 70-c989m.rules (non-root uaccess for 0c45:8006 runtime + 0c45:7040 BootROM)
├── docs/                  # REQUIREMENTS.md, DESIGN.md, DESIGN.png, IMPLEMENTATION.md, TASKS.md
└── rust/                  # Cargo workspace (MIT)
    ├── Cargo.toml
    ├── crates/
    │   ├── c989m-core/    # Pure Rust library: SONiX runtime & Mask-ROM ISP protocols, firmware loader,
    │   │                  #   strict validators, 114-key physical matrix, profiles, backup, probe, diagnostics
    │   └── c989m-gui/     # Native egui/eframe desktop binary (`c989m-gui`)
    └── assets/            # Desktop entry + embedded fonts (Fira Sans Regular/SemiBold + DejaVu Sans Mono)
```

### Architectural Separation of Concerns

![Cloud Nine C989M Rust Architecture Blueprint](DESIGN.png)

```mermaid
flowchart LR
    subgraph GUI["c989m-gui (eframe / egui — 60fps UI Thread)"]
        Views["Views & Custom Widgets<br/>(Split Keyboard, Smart Wheel, Color Wheel,<br/>Review & Apply, Firmware Flash Modal, Setup Modal)"]
        State["AppState<br/>(DeviceSnapshot + FirmwareInfo vs<br/>Staged WorkingTables + Live Diff)"]
        Views <--> State
    end

    subgraph Worker["Background HID Worker Thread"]
        Loop["Serialized Command Loop<br/>(single handle + flock c989mctl.lock)"]
    end

    subgraph Core["c989m-core (Zero-UI Rust Library)"]
        Proto["protocol + validation<br/>(04 18 / 04 op / 04 02 / 04 f0)"]
        Fw["firmware<br/>(PE32/ZIP/HEX/BIN + 04 05 + SN32F248B ISP)"]
        Model["keymap + codec + layout<br/>(114-key 18-col matrix + split geometry)"]
        Prof["profile (TOML/JSON) + diff + backup + probe"]
        Diag["diagnostics<br/>(Linux USB 8006/7040 + udev + HID-BPF)"]
    end

    subgraph Transport["DeviceTransport & IspTransport Traits"]
        Live["HidapiTransport<br/>(USB 0c45:8006 Runtime +<br/>0c45:7040 BootROM Recovery if00)"]
        Mock["MemoryDevice + MockIspDevice<br/>(Demo Mode & Offline Unit Tests)"]
    end

    State -- "WorkerCmd (mpsc)" --> Loop
    Loop -- "WorkerEvent + request_repaint()" --> State
    Loop --> Core
    Proto --> Transport
    Fw --> Transport
    Transport --> Live
    Transport --> Mock
```

**Core design invariants:**
1. **`c989m-core` has zero UI dependencies** (`egui` never leaks into core). Every runtime protocol guardrail, `PE32`/`.rsrc` PKZIP + `I32HEX` (`0x00` gap-fill) firmware parser, `SR-7`–`SR-10` ISP safety gate, table validator, profile engine, and diff planner is independently testable via `cargo test` against `MemoryDevice` and `MockIspDevice`.
2. **All USB HID & ISP I/O happens off the UI thread** in a single serialized background worker holding `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock`. Because runtime SONiX feature reports require ~20 ms pacing per 64-byte chunk (~0.5–1.0 s per table) and a full `1,024`-page `SN32F248B` firmware update + USB re-enumeration + 5-table restore spans ~9–12 s (`>= 8 ms` per ISP page), running asynchronously prevents UI frame stalls and guarantees neither `04 18` sessions nor `1,024`-chunk ISP streams can ever interleave.
3. **Staged Editing + Explicit Diff-Only Internal NOR Flash Writes:** Every routine UI interaction mutates an in-memory `DeviceTables` buffer (`2,560 B` total across all 5 runtime tables in `SN32F248B` internal NOR flash `0x9080..0xA6BF`). Live diffing against the last-read `DeviceSnapshot` runs in microseconds, programming only changed tables when the user clicks **Apply** — while full-chip **Firmware Update & Recovery** always runs through its own dedicated pre-flight inspector and non-skippable confirmation/progress modal.

---

## 2. `c989m-core` Library Design

### 2.1 Module Breakdown

| Module | Responsibility | Key Types / Contracts |
| :--- | :--- | :--- |
| `protocol` | Runtime `04 18` wire constants, 16-bit LE byte-sum checksum (`04 02`), read-only `04 05` Device Info (`2` chunks = `128 B` @ `0x9000`), `DeviceTransport` trait, `SonixSession` engine, `HidapiTransport` (`0c45:8006` + `0c45:7040` discovery), `MemoryDevice` | `TableId` (`Top`, `Lighting`, `Settings`, `Wheel`, `Fn`), `TableSpec`, `DeviceTables`, `DeviceMode` (`Runtime`, `BootRomRecovery`), `DeviceInfoReport`, `DeviceTransport`, `HidapiTransport`, `MemoryDevice`, `ProtocolError` |
| `firmware` | Audited pure-Rust in-memory firmware container loader (`object` `PE32` `.rsrc` `RT_RCDATA/4011` + `zip` DEFLATE → UTF-16LE `UISettings.ini` + `SN32F240B_32.hex` with `RT_RCDATA/4012 == 0x00`, `ihex` standalone `I32HEX`, 64 KiB `.bin`, and `sha2` SHA-256), **`0x00` gap-fill** (`0xE660..0xFFFB`) & 16-bit LE **halfword** checksum (`0x7855` for `v1.82`), `SR-7` structural/authenticity validator, `04 05` + `bcdDevice` version reader, `IspTransport` (hot `0c45:8006` `AA 42 89 5A...` → in-place `bx 0x1FFF0301` + cold-boot `0c45:7040`), `MockIspDevice`, and 10-stage atomic ISP update/recovery pipeline | `FirmwareContainerFormat` (`Pe32Exe`, `IntelHex`, `RawBin`), `FirmwareImage`, `FirmwareInspection`, `FirmwareValidationOpts`, `FirmwareVersion` (`BcdVersion`), `IspTransport`, `MockIspDevice`, `FirmwareUpdateOpts`, `FirmwarePhase`, `FirmwareUpdateReport`, `FirmwareError` |
| `validation` | Strict pre-flight runtime table validators (exact mirror of `c989m/restore.py`: sizes, `0xaa 0x55` tails, lighting mode records `0..19` + chunk 17, zero padding, `0x80` per-key prefixes, Smart Wheel `0..5` bounds) | `ValidationResult { valid, errors, warnings, checksum }`, `validate_table(id, &[u8])` |
| `codec` | Encoding/decoding of 4-byte keymap entries, 16-byte lighting mode records, 4-byte Smart Wheel records (`0..5`: `Volume`, `Task Switcher`, `Vertical Scroll`, `Display Brightness`, `Horizontal Scroll`, `Keyboard Backlight`), RGB hex | `KeyBinding` enum (`Default`, `Blank`, `Key { mods, usage }`, `Mouse(u8)`, `Consumer(u16)`, `HostTrigger(u8)`, `Raw([u8; 4])`), `LightMode`, `LightRecord`, `WheelFunc`, `WheelSlot`, `Rgb` |
| `keymap` | 159-slot keymap & 144-slot LED matrices covering all 114 physical keys in the 18-column row stride (exact parity with `c989m/keymap.py`; zero `VerificationStatus` scaffolding), aliases | `SlotInfo { slot, name, row, col, section, aliases }`, `resolve_key_slot`, `resolve_led_slot`, `key_slot_label`, `led_slot_label` |
| `layout` | Physical 2D ergonomic geometry of the Cloud Nine C989M for rendering & hit-testing | `PhysicalKey { id, label, sublabel, slot: Option<u8>, x, y, w, h, angle_deg, cluster, locked }`, `LightingZone` presets (`All`, `Wasd`, `Qwerdf`, `Digits`, `Numpad`, `Macros`, `Arrows`) |
| `diff` | Byte-level + semantic diff between two `DeviceTables` snapshots | `TableDiff { table, changed_bytes, details: Vec<String> }`, `DeviceDiff` |
| `profile` | 100% `c989mctl`-compatible TOML & JSON declarative profiles + local profile library manager | `Profile`, `load_profile`, `export_profile`, `plan_profile`, `ProfileLibrary` (`~/.config/c989m/profiles/`) |
| `backup` | 5-table `.bin` directory / single-file discovery, `fsync`-persisted pre-flash backup writer, pre-flight validation, diff-only restore | `discover_backups`, `write_backup`, `write_atomic_fw_backup`, `plan_restore`, `apply_restore` |
| `probe` | 6-color batch LED Hardware Tester across the 12 physical key groups (`Macros`, `Nav`, `Numpad`, `Bottom`, `Row0`..`Row6`, `All`) with mandatory pre-write `0x12` backup & restore | `PROBE_PALETTE`, `ProbeGroup`, `ProbeEntry`, `ProbeBatch`, `build_probe_lighting`, `save_original_lighting` |
| `diagnostics` | Read-only host environment checks (`#[cfg(target_os = "linux")]` + stub on non-Linux targets) covering runtime `0c45:8006` & BootROM `0c45:7040` USB enumeration, `udev` `if00` `uaccess` coverage for both PIDs, and `F13`–`F24` HID-BPF byte `0x3c == 0xff` | `HostDiagnostics`, `UsbPresence` (`Runtime8006`, `BootRom7040`, `Missing`), `CheckStatus` (`Ok`, `Warning`, `Error`, `NotApplicable`), `DiagnosticCheck { title, status, summary, fix_command }` |

### 2.2 Cross-Language Compatibility Contract (Python `c989mctl` ↔ Rust `c989m-core`)

- **100% Standalone Independence (Zero Cross-Stack Dependency):** `c989m-gui` (Rust, built directly on `c989m-core`) and `c989mctl` (Python 3.11+ stdlib) are completely independent native implementations with **zero build-time or runtime dependency on each other**. Neither binary invokes the other as a subprocess; GUI users need zero Python runtime, and CLI/headless users need zero Rust binary. Interoperability is purely contract-based via identical wire protocols, file formats, and an optional advisory lockfile.
- **Binary table backups (`.bin`):** Identical filenames (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`), identical byte layouts across internal `SN32F248B` NOR flash `0x9080..0xA6BF`, identical `0xaa 0x55` tail positions, and identical 16-bit LE byte-sum checksums (`04 02`).
- **Firmware ingestion, inspection & ISP state machine (`c989m/firmware.py` ↔ `c989m_core::firmware`):**
  - Both stacks decode official `C989_FW_Upgrade_V*.exe` (`PE32` `.rsrc` `RT_RCDATA/4011` PKZIP → `Settings\UISettings.ini` + `Settings\FWFiles\SN32F240B_32.hex`), standalone `.hex` (`I32HEX`), and raw `64 KiB` `.bin` images purely in memory with zero external tools (`wine`, `7z`, `wrestool`).
  - Both stacks enforce **`0x00` gap fill** across unpopulated internal NOR flash (`0xE660..0xFFFB`), yielding identical 64 KiB SHA-256 digests (`f1ab212de3f3...` for `v1.82`) and identical 16-bit LE **halfword** ISP checksums (`sum(uint16_le) & 0xFFFF == 0x7855` for `v1.82`, avoiding the `0xFF`-fill `0x6B87` trap).
  - Both stacks enforce identical `SR-7`–`SR-11` safety guardrails, query live firmware versions consistently via runtime `04 05` (`0x9008..0x9009` LE BCD) + USB `bcdDevice`, and write pre-flash safety backups in the exact same 5-file `.bin` format under `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/` so a backup written by `c989m-gui` can be restored by `c989mctl restore` (or `c989mctl firmware update --restore-from`) and vice versa.
- **Declarative profiles (`.toml` / `.json`):** Identical schema (`[meta]`, `[lighting]`, `[lighting.per_key]`, `[wheel]`, `[keymap.top]`, `[keymap.fn]`, `[settings]`), Smart Wheel function names (`volume`, `task`, `scroll`, `brightness`, `hscroll`, `backlight`), and key-spec syntax (`f13`, `ctrl+shift+x`, `mouse:back`, `consumer:0x0183`, `blank`, `default`, `raw:XXXXXXXX`).
- **Keymap & LED matrix (114 physical keys, 18-column stride):** Canonical names, aliases, logical sections, and slot numbers (`0..158` keymap, `0..143` LED) stay in strict parity between `c989m-core/src/keymap.rs` and `c989m/keymap.py` as clean `(slot, name, row, col, section, aliases)` records (zero `VerificationStatus` / per-slot provenance-note scaffolding, enforced via shared fixture tests in `cargo test` and Python unit tests).
- **Cross-process advisory HID lock (`c989mctl.lock`):** `$XDG_RUNTIME_DIR/c989mctl.lock` (with `$C989M_LOCK_FILE` override and per-UID `/tmp/c989mctl-<uid>.lock` fallback) is strictly an optional OS-level advisory USB bus traffic light — never an IPC coupling between Rust and Python — so concurrent processes like background Hyprland RGB mode hooks (`hypr/c989m-hook.sh`) or simultaneous CLI/GUI invocations cannot inject a `04 18` packet mid-transaction or mid-firmware-flash (`SR-11`, holding `flock` continuously across backup → ISP flash → USB reboot → 5-table restore).

### 2.3 Runtime Table Write Safety Pipeline (`04 18` → `04 f0`)

Every runtime configuration write (`Apply`, `Restore`, `LED Tester`) executes this 5-gate pipeline inside `c989m-core` (remaining 100% active even when power users enable `skip_apply_confirm` in `gui.toml`):
1. **Structural Gate (`SR-3`):** `validate_table(id, payload)` must return `valid == true` (zero errors).
2. **Diff Gate (`SR-4`):** Compare `payload` against live `DeviceSnapshot`; skip unchanged tables to minimize internal `SN32F248B` NOR flash wear (unless *Force write unchanged* is explicitly requested in Restore).
3. **Chunk-Length Gate (`SR-1`):** Assert `payload.len() == spec.chunks * 64` (hard compile-time constant per opcode, protecting `0x27` `Fn` at `0xA440..0xA6BF` from overrunning Cortex-M0 code at `0xA6C0`).
4. **Device Byte-Sum Gate (`SR-2`):** Send `04 18` → `04 <write_op> ... <chunks>` → chunks → `04 02`; verify device-returned 16-bit LE byte sum matches local `checksum16(payload)`. Abort **before** `04 f0` on any mismatch!
5. **Commit & Read-Back Gate:** After `04 f0` programs the changed 64-byte pages in internal NOR flash, read back via `04 <read_op>` (when verification is enabled) and assert byte-for-byte equality with `payload`.

### 2.4 End-to-End Firmware Update & BootROM Recovery Pipeline

Because `SN32F248B` ISP Step 3 (`0x05`) mass-erases all `64 KiB` of internal NOR flash (`0x0000..0xFFFF`) — overwriting the embedded runtime config tables at `0x9080..0xA6BF` with factory defaults — `c989m-core::firmware` and `c989m/firmware.py` execute a deterministic **10-stage safety pipeline**:

```mermaid
flowchart TD
    S1["1. Image Gate (SR-7)<br/>Decode PE32/HEX/BIN in-memory with 0x00 gap fill;<br/>verify 64 KiB, ARMv6-M vectors, 0c45:8006/8009,<br/>AA 42 89 5A... magic, aa 55 tails & CS1 footer"]
    S2["2. Exclusive Host & UI Lock (SR-11)<br/>Acquire flock(c989mctl.lock), defer SIGINT/SIGTERM,<br/>lock GUI navigation & window close"]
    S3{"Connected Device Mode?"}
    S3A["3. Pre-Flash 5-Table Backup (SR-9)<br/>Read & validate 0x10/0x12/0x16/0x24/0x26;<br/>atomic write + fsync to fw-backups/&lt;ts&gt;/"]
    S4["4. OEM Enter-ISP Trigger (SR-8.1)<br/>SET_REPORT(AA 42 89 5A FF 71 62 CC) on 0c45:8006 if00<br/>-> in-place bx 0x1FFF0301 (no USB re-enum)"]
    S5["5. ISP 0x01 Handshake & Chip-ID Gate (SR-8.2)<br/>Require echo + 0xFAFAFAFA ACK + Chip ID 0x00000320<br/>+ sec != 0xAA55; capture CodeOption[15:0]"]
    S6["6. ISP 0x03 Preserve CodeOption + CS1<br/>Wait 20 ms; TX 03 AA 55 00 &lt;opt&gt; 5A 5A (no RX)"]
    S7["7. ISP 0x05 Unlock, Erase & Arm 1,024 Pages<br/>TX start=0x00000000, count=0x0400; verify 0xFAFAFAFA"]
    S8["8. Stream 1,024 × 64B Raw Pages<br/>0x0000..0xFFFF @ >= 8 ms/page + live progress events"]
    S9{"9. Pre-0x07 Halfword Checksum Gate (SR-10)<br/>GET_REPORT rx[8..9] == sum(uint16_le) & 0xFFFF?"}
    S9ERR["HOLD IN BOOTROM (Do NOT send 0x07!)<br/>MCU stays live in Mask-ROM ISP for safe retry"]
    S10["10. ISP 0x07 Reboot + Re-Enum + Restore<br/>Poll 0c45:8006, verify 04 05 / bcdDevice version,<br/>restore 5 tables via validated 04 18 -> 04 f0"]

    S1 --> S2 --> S3
    S3 -- "Runtime 0c45:8006" --> S3A --> S4 --> S5
    S3 -- "Cold-Boot Recovery 0c45:7040" --> S5
    S5 --> S6 --> S7 --> S8 --> S9
    S9 -- "Mismatch / Error" --> S9ERR
    S9 -- "Match (e.g. 0x7855)" --> S10
```

1. **Stage 1 — Offline Image Ingestion & Structural/Authenticity Gate (`SR-7`):**
   - Parse `.exe` (`PE32` `.rsrc` `RT_RCDATA/4012 == 0x00` + `RT_RCDATA/4011` PKZIP → `UISettings.ini` + `SN32F240B_32.hex`), `.hex` (`I32HEX`), or `.bin` (`65,536 B`) in memory, pre-filling the 64 KiB buffer with **`0x00`** (`0xE660..0xFFFB`).
   - Require exact `65,536 B` size, valid ARMv6-M `Initial_SP` (`0x20000100..=0x20002000`, word-aligned) and odd Thumb `Reset_Handler` (`0x000000C1..0x0000FFFB`, bit `0 == 1`), embedded `0c45:8006`/`0c45:8009` USB Device Descriptor, embedded C989 OEM Enter-ISP magic (`AA 42 89 5A FF 71 62 CC`), factory `0xaa 0x55` config tails (`0x90BE`, `0x933E`, `0x978E`, `0xA3FE`, `0xA43E`, `0xA6BE`) unless explicit CLI `--allow-custom-firmware` override, and `CS1` security word `55 55 AA AA` at `0xFFFC..0xFFFF`. Compute the expected 16-bit LE halfword sum (`0x7855` for `v1.82`). Abort with zero USB traffic on any failure.
2. **Stage 2 — Exclusive `c989mctl.lock`, Signal Deferral & Full UI Lock (`SR-11`):**
   - Acquire an exclusive `flock` on `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock` and hold it across the full transaction through Stage 10. Defer `SIGINT`/`SIGTERM` in `c989mctl` and lock navigation/modal-close/window-close in `c989m-gui` during the critical flash phases.
3. **Stage 3 — Mandatory `fsync`-Persisted 5-Table Pre-Flash Disk Backup (`SR-9`):**
   - In runtime mode (`0c45:8006`), read all 5 user tables (`0x10`, `0x12`, `0x16`, `0x24`, `0x26`) with `04 02` checksum verification, run `validate_table` (`SR-3`) on each, atomically write all 5 `.bin` files to `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/`, and `fsync` every file plus the directory **before** sending `AA 42 89 5A...` (written even when `--factory-defaults` is requested, guaranteeing an on-disk safety net; skipped only when starting from cold-boot `0c45:7040`, where an optional `--restore-from <DIR>` backup directory is pre-validated here instead).
4. **Stage 4 — C989 OEM Enter-ISP Trigger & In-Place Hot Mask-ROM Entry (`SR-8.1`):**
   - On runtime `0c45:8006` (`if00`), send `SET_REPORT(0x00, AA 42 89 5A FF 71 62 CC + 00*56)` — never SONiX's generic `AA 55 A5 5A...` — so non-C989 `0c45:8006` keyboards ignore the trigger harmlessly. On C989M, the M0 EP0 ISR (`0x1322..0x1358` → `0x014C`) jumps via **`bx 0x1FFF0301`** into the `SN32F248B` Mask-ROM **in-place without dropping USB D+ or re-enumerating**. Wait `10..50 ms` and continue on the exact same `if00` `hidraw` handle (re-opening `0c45:7040` only if the kernel disconnects the handle). In cold-boot `0c45:7040` recovery mode, skip directly to Stage 5.
5. **Stage 5 — ISP `0x01` Handshake, Chip-ID `0x00000320` & `sec != 0xAA55` Gate (`SR-8.2`):**
   - Send `01 AA 55 00...`, wait `>= 10 ms`, and read `GET_REPORT`. Require exact echo `01 AA 55 00`, BootROM ACK `FA FA FA FA` (`0xFAFAFAFA`), `SN32F248B`/`SN32F240B` Chip/ROM ID `20 03 00 00` (`0x00000320` LE), and Code Security halfword `rx[14..15] != 55 AA` (`0xAA55` LE). Preserve `CodeOption` low 16 bits (`rx[12..13]`) verbatim. Abort before any erase on mismatch.
6. **Stage 6 — ISP `0x03` Preserve `CodeOption` + Set `0x5A5A` (`CS1`):**
   - Wait `20 ms`, then send `03 AA 55 00 <opt_lo> <opt_hi> 5A 5A 00...` (`SET_REPORT` only; no `GET_REPORT` is issued for `0x03`).
7. **Stage 7 — ISP `0x05` Unlock, Mass-Erase 64 KiB & Arm `1,024` Pages:**
   - Send `05 AA 55 00 00 00 00 00 00 04 00...` (`start_addr = 0x00000000`, `chunk_count = 0x0400 = 1,024`), wait `>= 10 ms` (allowing `1,000..5,000 ms` transfer timeout for mass-erase EP0 NAK stretching), and verify `GET_REPORT` returns `05 AA 55 00 FA FA FA FA`.
8. **Stage 8 — Stream `1,024 × 64 B` Raw Firmware Pages (`>= 8 ms` Pacing + Live Progress):**
   - Stream unmodified pages `0..1023` (`0x0000..0xFFFF`) sequentially via `SET_REPORT` (Report ID `0x00` + raw 64 firmware bytes, no command header, no intermediate `GET_REPORT`) with **`>= 8 ms` post-write pacing** after every chunk (including chunk `1,023`), emitting per-chunk progress updates (`i + 1` of `1,024`) to the worker event channel / CLI progress bar.
9. **Stage 9 — Pre-`0x07` Mask-ROM Halfword Checksum Gate (`SR-10`):**
   - Read the post-stream completion `GET_REPORT` (`05 AA 55 00 FA FA FA FA <csum_lo> <csum_hi>...`; no `0x06` request packet exists on `SN32F2xx`) and assert `uint16_le(rx[8..9]) == expected_halfword_checksum` (`0x7855` for `v1.82`). **If mismatched or unreadable, abort WITHOUT sending `0x07`** so the MCU remains live in Mask-ROM ISP mode for immediate retry rather than resetting into corrupt flash.
10. **Stage 10 — ISP `0x07` Reboot, `0c45:8006` Re-Enumeration Poll, Version Verify & 5-Table Restore:**
    - Send `07 AA 55 00...` (`SET_REPORT`, no RX; MCU jumps to user `Reset_Handler` and re-enumerates USB). Poll up to `10 s` for `0c45:8006` (`if00`), verify the live firmware version via `04 05` (`0x9008..0x9009`) and USB `bcdDevice`, and — when configuration preservation is active (or `--restore-from <DIR>` was provided in `0c45:7040` recovery) — automatically restore all 5 backed-up tables through the 5-gate `04 18` → `04 <write_op>` → `04 02` → `04 f0` + read-back pipeline, re-read the live `DeviceSnapshot`, and release `c989mctl.lock`.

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
| `accent_magenta` | `#E040FB` | Cloud Nine signature accent: modified-key dot, `Fn` layer indicator, primary **Apply** CTA |
| `status_ok` | `#34D399` | Connected / Ready / Validated (`SR-3` table & `SR-7` firmware pass) badges |
| `status_warn` | `#FBBF24` | `0c45:7040` BootROM Recovery Mode banner, BPF patch missing, pending changes |
| `status_err` | `#F87171` | Validation errors, permission denied, pre-`0x07` checksum mismatch alert |

### 3.2 Typography & Iconography
- **Embedded Fonts (`rust/assets/fonts/`, zero system-font guesswork):**
  - UI Sans: **`Fira Sans`** (`Regular` + `SemiBold`, SIL OFL-1.1) embedded via `include_bytes!` for crisp labels, headings, badges, and keycap legends.
  - Technical Mono: **`DejaVu Sans Mono`** embedded for RGB/BCD hex codes (`#22D3EE`, `0x7855`), SHA-256 digests, slot coordinates (`slot 17 · r0,c17`), diff previews, `settings_0x16.bin` hex inspection, and copyable Linux setup commands.
  - **Self-Contained Single-Binary License Compliance (`OFL-1.1` Condition 2 & MIT):** Both the project `LICENSE` (MIT) and `rust/assets/fonts/LICENSES.txt` (`Fira Sans` SIL OFL-1.1 + `DejaVu Sans Mono` Bitstream Vera / Arev notices) are embedded directly into `c989m-gui` via `include_str!`, viewable offline from the terminal via `c989m-gui --licenses` and inside **System → About** (*"View MIT & Font Licenses"*), ensuring legal redistribution compliance even when `c989m-gui` is copied as a standalone executable.
- **Custom Vector Icons:** Crisp geometric `egui::Painter` icons for the 6 nav rail buttons (gear, profile card, keyboard grid, sun/LED, Smart Wheel ring, crosshair LED tester) plus lock/check/copy/refresh/chip icons—never raw Unicode emoji fallback glitches across Linux setups!

### 3.3 Window Layout Blueprint (`1240 × 820` default, responsive down to `960 × 680`)

```
┌──────┬──────────────────────────────────────────────────────────────────────────────┐
│ [C9] │  Cloud Nine C989M   [Top Layer | Fn Layer]    [● Connected · v1.82]  [Diff: 2] [Discard] [Apply] │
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
│ [⚙]  │               │    + Color Wheel + Zones / Smart Wheel / LED Tester / Sys)   │
└──────┴───────────────┴──────────────────────────────────────────────────────────────┘
```

*(When attached to a board in cold-boot SONiX Mask-ROM recovery mode, the top-bar status pill switches to an amber **`[▲ BootROM Recovery · 0c45:7040]`** pill and auto-focuses **`System → Firmware Update & Recovery`** while keeping runtime table `Apply` disabled until firmware is restored.)*

### 3.4 View-by-View UX Specification

1. **Profiles (`[P]`) — Overview & Library**
   - Left drawer lists saved local profiles (`~/.config/c989m/profiles/*.toml`) with quick **Load into Workspace**, **Duplicate**, **Rename**, **Delete**, **Import (`.toml`/`.json`)**, and **Export (`.toml`/`.json`)**.
   - Main stage shows a read-at-a-glance overview mirroring ErgoFS's Profile screen: the visual keyboard (with overridden keys accented) above a compact **Smart Wheel 4-slot summary ring** and **Active Lighting summary pill**.

2. **Layout (`[⌨]`) — Top & Fn Keymap Editor**
   - Top segmented toggle switches `Top Layer` (Cyan accent) vs `Fn Layer` (Magenta accent).
   - Clicking any remappable key highlights it with a crisp cyan selection ring and populates the lower inspector:
     - **Selected Key Header:** `M1 · slot 17 (r0, c17) · Top Layer · Binding: f13` + quick buttons `[Reset to Default]` `[Disable / Blank]`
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
   - Left/Center: Custom-drawn **Smart Wheel** metallic notched dial with 4 glowing radial indicator orbs (`1`–`4`) connected to function dropdowns covering **all 6 hardware-verified modes (`0..5`)**: `0` `Volume`, `1` `Task Switcher`, `2` `Vertical Scroll`, `3` `Display Brightness`, `4` `Horizontal Scroll` (`hscroll`), and `5` `Keyboard Backlight` (`backlight`).
   - Right: Shared HSV Color Wheel + swatches + Hex/R/G/B editor bound to the currently selected dial slot (`1`–`4`).

5. **LED Tester (`[⌖]`) — Built-In 6-Color LED Hardware Tester**
   - Flash-frugal physical RGB switch and matrix sanity-checker mirroring `c989mctl probe` (letting any C989M owner test their unit cleanly with zero per-slot verification-status clutter):
     - Physical test group selector (`Macros`, `Nav`, `Numpad`, `Bottom`, `Row 0..6`, `All`) with batch stepping (`Batch k of N`, up to 6 keys per batch) and probe brightness selector.
     - Renders the 6-color batch legend card (`RED`, `GREEN`, `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`) synchronized with live highlights on the split keyboard canvas.
     - **[Light Batch on Keyboard]** (automatically backs up `0x12` lighting to `~/.cache/c989m/probe-restore-0x12.bin` before writing) and prominent **[Restore Original Lighting]** button!

6. **System (`[⚙]`) — Device Identity, Firmware Update & Recovery, Backup/Restore, & Settings**
   - **Device Identity & Connection Card:**
     - Displays connected hardware (`Cloud Nine C989M (ErgoFS)`), controller MCU (`SONiX SN32F248B`), USB VID:PID (`0c45:8006 (if00)` in runtime mode, or an amber **`BootROM Recovery Mode (0c45:7040)`** status badge & callout when connected to a cold-boot recovery device), active `/dev/hidraw*` node, and live **Firmware Version** (`v1.82 · SN32F248B`, queried via runtime `04 05` Device Info + USB `bcdDevice`; shown as `Unprogrammed / Mask-ROM Bootloader` in `0c45:7040` mode).
     - `Live Hardware` / `Offline Demo` segmented switch, **[Re-read Device]**, **[Open Setup Checklist]**, and the **`☑ Confirm before flashing (Review & Apply modal)`** preference toggle (persisted in `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml` as `skip_apply_confirm` for routine table `Apply` writes).
   - **Firmware Update & Recovery Card:**
     - **[Select Firmware File…]** native file picker accepting `.exe` (`C989_FW_Upgrade_V*.exe`), `.hex` (`I32HEX`), and `.bin` (`64 KiB`) images — runs `c989m_core::firmware` offline `SR-7` inspection instantaneously with zero USB traffic (available in Live Runtime, `0c45:7040` BootROM Recovery, and Offline Demo Mode).
     - **Pre-Flight Verified Image Summary Badge & Metadata:** Shows green `Verified C989M Firmware` (or red `Blocked · Invalid Image` with specific `SR-7` failure reasons), container source (e.g. `PE32 RT_RCDATA/4011 → SN32F240B_32.hex`), target MCU (`SN32F248B`), embedded version (`v1.82`, compared against onboard firmware), 16-bit LE halfword checksum (`0x7855`), and `0x00`-filled 64 KiB SHA-256 prefix (`f1ab212d…`).
     - **Configuration Preservation Controls:**
       - *Runtime mode (`0c45:8006`):* **`☑ Preserve keymaps, lighting & Smart Wheel`** checkbox (**default ON** — automatically backs up all 5 user tables to `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/` before ISP entry and restores them after `0c45:8006` re-enumerates; unchecking still writes the pre-flash disk backup per `SR-9` while leaving factory defaults active post-update).
       - *BootROM Recovery mode (`0c45:7040`):* Explains that runtime tables cannot be read while in Mask-ROM bootloader mode and offers an optional **[Restore Backup Folder After Recovery…]** directory selector (defaulting to the latest `~/.local/state/c989m/fw-backups/<ts>/` snapshot if present).
     - **[Update Firmware…]** CTA (labeled **[Recover Keyboard Firmware…]** in `0c45:7040` mode, or **[Simulate Firmware Update…]** in Offline Demo Mode; disabled whenever `SR-7` validation fails) opening the dedicated **Firmware Flash Confirmation & Progress Modal**.
   - **Backup & Validated Restore Card:**
     - **[Backup All 5 Tables…]** and **[Restore from Backup…]** (100% byte-compatible with `c989mctl backup` / `c989mctl restore`, running strict `SR-3` validation before any write).
   - **Layer Maintenance, Settings (`0x16`) Read-Only Hex Inspector & About Cards:**
     - **[Reset Top Layer to Defaults]** / **[Reset Fn Layer to Defaults]** (staged into `WorkingTables` for diff review), read-only `settings_0x16.bin` 64-byte hex & `aa 55` tail inspector (`Fn Momentary/Toggle` kept read-only until byte-verified on hardware), app version, MIT + embedded font attribution summary, and a **[View MIT & Font Licenses]** viewer rendering the compile-time embedded `LICENSE` and `rust/assets/fonts/LICENSES.txt` texts directly from the single binary (mirroring `c989m-gui --licenses` to satisfy `OFL-1.1` Condition 2).

7. **Modals: Review & Apply, Firmware Flash Confirmation & Progress, and Native Setup Checklist**
   - **Review & Apply Modal (Routine Table Writes):** Triggered by top-bar **Apply** (unless `skip_apply_confirm = true` in `gui.toml`, in which case **Apply** runs the 5-gate diff-only write directly). Lists each table (`Will flash` in magenta vs `Unchanged` in muted gray), human-readable slot/LED/wheel diffs, internal NOR flash write summary (*"Will flash 1 of 5 tables"*), read-back verification toggle, *Skip this dialog next time* checkbox, and **[Cancel]** / **[Flash to Keyboard]** with live chunk progress.
   - **Firmware Flash Confirmation & Progress Modal (Full-Chip ISP Update / Recovery):**
     - **Never bypassed by `skip_apply_confirm`:** Full-chip `64 KiB` erase/program always requires explicit confirmation in this dedicated modal (and explicit interactive prompt or `--yes` in `c989mctl firmware update`).
     - **Pre-Start Confirmation View:** Displays current device state (`0c45:8006 · v1.82` or `0c45:7040 · BootROM Recovery`), verified image badge (`v1.82 · SN32F248B · Halfword Checksum 0x7855 · SHA-256 f1ab212d…`), exact pre-flash backup directory (`~/.local/state/c989m/fw-backups/<timestamp>/`), post-reboot table restore plan, and a prominent warning (*"Do not unplug the keyboard during firmware programming (~10s)"*) with **[Cancel]** and **[Confirm & Flash Firmware]**. In **Offline Demo Mode**, displays a cyan `Demo Simulation — Zero Hardware I/O` banner and safely steps through the 10-stage state machine against `MockIspDevice`.
     - **Active Locked Progress View (`SR-11`):** Locks all background UI navigation, `Esc` dismissal, and window close (`ViewportCommand::CancelClose`) until the ISP transaction reaches a safe terminal state. Displays a 6-step milestone list (*1. Back up 5 tables → 2. Enter Mask-ROM ISP → 3. Verify SN32F248B (`0x0320`) & Erase 64 KiB → 4. Stream `1,024 × 64 B` pages → 5. Verify `0x7855` BootROM checksum → 6. Reboot `0c45:8006` & restore 5 tables*) plus a smooth `0..1,024` page progress bar and elapsed timer.
   - **Native Linux Setup Checklist Modal:** Opened by clicking the top-bar status pill, **Open Setup Checklist** in `System`, or the `F13`–`F24` hint banner. Renders 3 live read-only diagnostic cards (zero `sudo`, zero browser, zero WebKit):
     1. **USB Enumeration (`0c45:8006` Runtime / `0c45:7040` BootROM):** Green if `0c45:8006` is connected, Amber (`BootROM Recovery Mode detected — ready to flash in System`) if `0c45:7040` is connected, Red if neither PID is present.
     2. **Non-Root `hidraw` & BootROM `udev` Access (`udev/70-c989m.rules`):** Green when the active `if00` `/dev/hidraw*` node opens `O_RDWR` and `/etc/udev/rules.d/70-c989m.rules` grants `TAG+="uaccess"` on `bInterfaceNumber=="00"` for **both** `0c45:8006` (runtime) and `0c45:7040` (BootROM recovery); Amber/Red with a one-click copyable install/reload command if missing or outdated.
     3. **`F13`–`F24` Descriptor Patch (`udev-hid-bpf`):** Green if `0c45:8006` `report_descriptor[60] == 0xff`, Amber with copyable install command if stock `0x65` (or `NotApplicable` while attached in `0c45:7040` BootROM mode).
     Includes one-click **[Copy]** per command and **[Re-check Environment]** button.

### 3.5 CLI Firmware UX Parity (`c989mctl`)
To give scriptable and headless Linux users exact parity with `c989m-gui`:
- `c989mctl status` prints live runtime firmware version (`Firmware: 1.82 (BCD 0x0182)`) alongside lighting/wheel summaries, or clearly reports `SONiX SN32F248B Mask-ROM ISP Recovery Mode (0c45:7040)` with recovery command guidance.
- `c989mctl firmware version` queries and displays runtime `04 05` (`0x9000..0x907F`) + USB `bcdDevice`.
- `c989mctl firmware inspect <FILE> [--json]` performs 100% offline container extraction (`PE32` `.exe` / `.hex` / `.bin`), `0x00`-filled 64 KiB SHA-256 + `0x7855`-style halfword checksum calculation, and `SR-7` structural check reporting.
- `c989mctl firmware update <FILE> [--dry-run] [--factory-defaults] [--restore-from DIR] [--allow-custom-firmware] [--yes]` executes the exact 10-stage `§2.4` pipeline with terminal phase/chunk progress and `SIGINT`/`SIGTERM` deferral across erase-to-verify (`SR-11`).

---

## 4. Physical Split Keyboard Geometry Model

To ensure the interactive keyboard canvas looks genuinely sharp and faithfully reflects the C989M ErgoFS hardware (matching official ErgoFS geometry and 18-column matrix coordinates proven on retail C989M `v1.82` hardware):

- **Coordinate Unit (`1u`):** Standard 1u keycap pitch = `1.0` logical unit (rendered dynamically from available canvas width, typically `38–48 px` per `1u`, with `3 px` inter-key gap and `5 px` corner radius).
- **Split Ergonomic Geometry:**
  - The keyboard is composed of **5 logical visual clusters** rendered on a unified subtle desk-mat frame:
    1. **Left Macro/Edit Column (`2 × 5` grid):** `Select All` (`90`), `M1` (`17`) | `Copy` (`18`), `M2` (`35`) | `Paste` (`36`), `M3` (`53`) | `Cut` (`54`), `M4` (`71`) | `LFn` (`72`, locked), `☀` (`None` keymap / verified LED slot, locked).
    2. **Left Main Half** (subtle ergonomic inward tilt / angled split border matching ErgoFS): `Esc` + `F1–F5`, `` ` 1–6 ``, `Tab Q–T`, `Caps A–G`, `LShift Z–B`, `LCtrl LWin LAlt LSpace`.
    3. **Right Main Half** (symmetric split gap): `F6–F12`, `7–0 - = Bks`, `Y–P [ ] \`, `H–; ' Enter`, `N–/ RShift`, `RSpace RAlt RFn(locked) Menu RCtrl`.
    4. **Navigation & System Cluster:** `PrtSc ScrLk Pause`, `Ins Home PgUp`, `Del End PgDn`, inverted-T `↑ ← ↓ →`.
    5. **Numpad Cluster:** `Num / * -`, `7 8 9`, tall `2u` `+`, `4 5 6`, `1 2 3`, tall `2u` `Enter`, wide `2u` `0`, `.`.
- **Hit-Testing:** Because each `PhysicalKey` stores its exact `(x, y, w, h)` rect (and optional rotation transform), both click selection and drag-to-paint hit-testing operate directly on the same geometry table—zero drift between what is drawn and what is clickable!
- **114-Key Physical Matrix Binding & Single-Unit Provenance (*YMMV*):** Every `PhysicalKey` binds to a clean `SlotInfo { slot, name, row, col, section, aliases }` entry in `c989m-core::keymap` covering the 114 physical keys in the 18-column matrix (including non-obvious coordinates `KP_7..KP_9 = 50..52`, `BACKSLASH = 67`, `ENTER = 85`, `LEFT..RIGHT = 99..102`, plus the hardware-only `☀` Backlight switch). Because all matrix coordinates, flash offsets, and ISP sequences were proven on a single retail C989M unit (`0c45:8006`, `v1.82`), development-era `VerificationStatus` scaffolding is omitted in favor of concise single-unit hardware provenance notes and the built-in 6-Color LED Hardware Tester.

---

## 5. Error Handling & Recovery Design

- **Unplugged Mid-Session (Runtime Config):** If a runtime `04 18` HID read/write fails with disconnect or I/O error, the worker transitions cleanly to *Disconnected* state, preserves the user's staged `WorkingTables` edits in memory (never silently wiping work), shows a non-destructive toast, and lets them reconnect and retry.
- **Runtime Checksum Abort (`04 02` before `04 f0`, `SR-2`):** If `04 02` byte sum disagrees before `04 f0`, `c989m-core` aborts commit and reports exact `dev_sum` vs `local_sum` in an error banner—internal NOR flash remains untouched.
- **Corrupt Backup or Invalid Firmware Image (`SR-3` / `SR-7`):** Structural validation errors (bad `aa 55` tails, wrong size, missing `AA 42 89 5A...` Enter-ISP magic, bad ARMv6-M vectors, wrong `CS1` footer, or non-C989 USB descriptor) are displayed inline with exact byte offsets and reasons **before** any USB communication or `AA 42 89 5A...` trigger is sent.
- **Pre-`0x07` BootROM Checksum Mismatch — Hold-in-BootROM Retry Path (`SR-10`):** If Stage 8/9 fails after mass-erase (`0x05`) or the Mask-ROM completion `GET_REPORT` halfword checksum (`rx[8..9]`) disagrees with the expected `0x00`-filled 16-bit LE halfword sum (`0x7855` for `v1.82`), `c989m-core` **deliberately withholds `0x07` (Reboot)**. Keeping the `SN32F248B` live in Mask-ROM ISP mode prevents resetting into half-written flash and lets the Firmware Flash Modal offer an immediate **[Retry Flash in BootROM]** action on the active ISP session (starting cleanly at ISP `0x01`/`0x05`).
- **Mid-Flash USB Disconnect / Power Loss → Cold-Boot `0c45:7040` USB Recovery:** If power drops or USB is unplugged mid-erase/mid-stream during an official firmware update, user flash is left unprogrammed, causing the `SN32F248B` Mask-ROM to cold-boot automatically as **`0c45:7040`** on next plug-in (`100%` USB-recoverable with zero case disassembly, accessible non-root via `udev/70-c989m.rules`). Reopening `c989m-gui` (or running `c989mctl firmware update <FILE> --restore-from ~/.local/state/c989m/fw-backups/<ts>/`) detects `0c45:7040`, flashes directly from ISP Step 1 (`0x01`), reboots into `0c45:8006`, and restores the pre-flash backup. *(Note: `--allow-custom-firmware` is restricted to explicit CLI opt-in with a clear warning that valid-vector custom ARM Cortex-M0 code that crashes before USB init or omits `AA 42 89 5A...` will not auto-fall into `0c45:7040` and requires physical PCB `BOOT`-pin/SWD recovery.)*
- **Post-Reboot Re-Enumeration Timeout or Config Restore Fallback:** If `0x07` reboots into the updated firmware (`0c45:8006`) successfully, but USB re-enumeration exceeds the poll timeout (e.g. `70-c989m.rules` not yet installed) or restoring any of the 5 backed-up tables fails, `c989m-gui` and `c989mctl` clearly distinguish *"Firmware updated ✓ — Configuration restore pending"*, display the exact preserved backup folder path (`${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/`), and offer one-click **[Retry Config Restore]** (or `c989mctl restore ~/.local/state/c989m/fw-backups/<timestamp>/`).
- **Window Close Guards:** If `device_diff.has_changes()` is true, `c989m-gui` warns before discarding unsaved staged edits; while an active ISP flash transaction (`Stage 2..9`) is running, window close requests are blocked (`SR-11`) with an explicit inline notice until the flash reaches a safe hold or completion state.
