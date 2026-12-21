# Cloud Nine C989M — Linux Configurator & Firmware Suite Implementation Specification

- **Companion Docs:** [REQUIREMENTS.md](REQUIREMENTS.md) → [DESIGN.md](DESIGN.md) → **IMPLEMENTATION.md** → [TASKS.md](TASKS.md)
- **Engineering Guardrails:** [RUST_BLUEPRINT.md](RUST_BLUEPRINT.md) (mandatory compiler lints, `#![forbid(unsafe_code)]`, exhaustive `match` discipline, TEA `UiAction` views, RAII locking, and Observer visual/code audit gates)
- **Status:** Approved v1.1 — Living Implementation Specification (syncs v1 shipped reality + folds in `SN32F248B` Firmware Inspection, Update, `0c45:7040` BootROM Recovery, `--licenses`, and `udev` across `c989m-core`, `c989m-gui`, and `c989mctl`)
- **Target Toolchains:**
  - **Rust:** `1.89+` (verified local: `rustc 1.100.1`, `cargo 1.100.1`, Edition `2024`, `#![forbid(unsafe_code)]`)
  - **Python:** `3.11+` (`100%` standard library — zero external PyPI packages)
- **Host Native Libraries:** `libudev` (`systemd-libs`), `wayland-client`, `xkbcommon`, `libGL`/`libEGL` (`hidapi`'s `linux/hid.c` `hidraw` backend is statically compiled via `linux-static-hidraw` so builds and prebuilt binaries do not depend on distro `libhidapi >= 0.15.0`)

---

## 1. Repository & Workspace Layout, Standalone Independence & Dependencies

### 1.1 Standalone CLI vs. GUI Independence & Directory Tree

**100% Standalone Native Implementations (Zero Cross-Stack Dependency):**
- `c989m-gui` (Rust desktop binary built directly on `c989m-core`) and `c989mctl` (Python 3.11+ CLI package `c989m/`) have **zero build-time or runtime dependency on each other**.
- Neither binary ever shells out to, imports, or requires the other: GUI users do not need Python installed, and CLI/headless users do not need a Rust toolchain or `c989m-gui` installed.
- Both stacks interoperate exclusively through byte-identical file schemas (`backups/*.bin`, `examples/*.{toml,json}`, `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/`) and an optional OS-level advisory lockfile (`$C989M_LOCK_FILE` → `$XDG_RUNTIME_DIR/c989mctl.lock` → `/tmp/c989mctl-<uid>.lock`) that acts strictly as a USB bus traffic light so concurrent processes (such as background Hyprland RGB hooks in `hypr/c989m-hook.sh`) cannot inject a `04 18` packet mid-transaction or mid-firmware-flash.

```text
c989m-linux/
├── LICENSE                                # MIT License (embedded into c989m-gui via include_str!)
├── c989mctl                               # Zero-dependency Python 3.11+ CLI entrypoint
├── c989m/
│   ├── __init__.py
│   ├── cli.py                             # Unified CLI router (status, rgb, perkey, wheel, remap, keys, profile, backup, restore, probe, firmware)
│   ├── protocol.py                        # Linux hidraw ioctl transport, 04 18/04 05/04 02/04 f0, 0c45:8006 & 0c45:7040 discovery, hid_lock
│   ├── firmware.py                        # Pure stdlib PE32 .rsrc/ZIP/I32HEX(0x00 fill)/BIN inspector, SR-7..SR-11 gates, SN32F248B ISP engine
│   ├── restore.py                         # Strict 5-table structural validators & diff-only restore
│   ├── codec.py                           # Key-spec, 20-mode lighting, RGB, & 6-mode Smart Wheel (0..5) codecs
│   ├── keymap.py                          # 159-slot keymap & 144-slot LED matrix (114 physical keys, clean SlotInfo)
│   ├── profile.py                         # Declarative TOML/JSON profile planner & exporter
│   └── probe.py                           # 6-color batch LED Hardware Tester & recovery restore
├── udev/
│   └── 70-c989m.rules                     # Non-root uaccess on if00 for runtime 0c45:8006 + BootROM recovery 0c45:7040
├── bpf/                                   # udev-hid-bpf F13–F24 report descriptor fixup (byte 60: 0x65 -> 0xff)
├── hypr/                                  # Hyprland Lua F13–F20 integration & c989mctl.lock-aware RGB hook
├── backups/                               # Baseline 5-table .bin dumps (shared Demo Mode & parity fixtures)
├── examples/                              # Shared declarative profile fixtures (examples/profile.toml)
└── rust/
    ├── .cargo/config.toml                 # Multi-threaded LLVM ld.lld link flag on Linux x86_64
    ├── Cargo.toml                         # Workspace root (v1.2.0, Edition 2024, rust-version 1.89, fat LTO + panic=abort)
    ├── Cargo.lock
    ├── assets/
    │   ├── fonts/
    │   │   ├── FiraSans-Regular.ttf       # SIL OFL-1.1 (English/UI Unicode-subsetted UI sans, ~59 KiB)
    │   │   ├── FiraSans-SemiBold.ttf      # SIL OFL-1.1 (English/UI Unicode-subsetted headings & keycap legends, ~63 KiB)
    │   │   ├── DejaVuSansMono.ttf         # Bitstream Vera / Arev (English/UI Unicode-subsetted monospace, ~152 KiB)
    │   │   ├── subset-fonts.sh            # Reproducible pyftsubset script preserving --name-IDs='*' & kerning/ligatures
    │   │   └── LICENSES.txt               # Full SIL OFL-1.1 + Bitstream Vera/Arev notices (embedded via include_str!)
    │   └── c989m.desktop                  # XDG desktop launcher entry
    └── crates/
        ├── c989m-core/
        │   ├── Cargo.toml
        │   └── src/
        │       ├── lib.rs                 # Public API re-exports & unified CoreError
        │       ├── protocol.rs            # TableId, TableSpec, OP_READ_DEVICE_INFO (0x05), PID_SONIX_BOOTROM (0x7040),
        │       │                          #   HidLockGuard (transaction-spanning + C989M_LOCK_HELD=1), HidapiTransport, MockHidTransport, MemoryDevice
        │       ├── firmware.rs            # Audited pure-Rust PE32 .rsrc (object) + PKZIP (zip) + I32HEX 0x00-fill (ihex) + SHA-256 (sha2),
        │       │                          #   halfword_checksum16, SR-7 validator, SonixIspDevice, MockIspTransport, 10-stage ISP pipeline
        │       ├── validation.rs          # Strict 5-table structural validators (1:1 mirror of c989m/restore.py, Smart Wheel 0..5)
        │       ├── codec.rs               # KeyBinding, LightMode, LightRecord, WheelFunc (0..5 incl. hscroll/backlight), Rgb
        │       ├── keymap.rs              # 159-slot keymap & 144-slot LED matrix (114 physical keys, zero VerificationStatus scaffolding)
        │       ├── layout.rs              # Physical 2D split ergonomic geometry & LightingZone presets
        │       ├── diff.rs                # Byte-level & semantic TableDiff / DeviceDiff
        │       ├── profile.rs             # TOML/JSON profile schema, diff-only planner, exporter, ProfileLibrary
        │       ├── backup.rs              # 5-file .bin discovery, fsync pre-flash backup writer (fw-backups/<ts>/), validated restore
        │       ├── probe.rs               # 6-color LED Hardware Tester across 12 physical groups, automatic 0x12 backup & restore
        │       └── diagnostics.rs         # Linux read-only USB (8006/7040) + udev (8006+7040) + HID-BPF checks + non-Linux stub
        └── c989m-gui/
            ├── Cargo.toml
            └── src/
                ├── main.rs                # eframe entry, CLI flags (--demo, --screenshot-dir, --licenses, --help)
                ├── app.rs                 # eframe::App shell, top bar, nav rail, SR-11 close/shortcut lock, 9-shot ScreenshotDriver
                ├── state.rs               # AppState, ConnectionMode (incl. BootRomRecovery), GuiPrefs (gui.toml), UiAction, Undo
                ├── theme.rs               # Custom dark charcoal + cyan/magenta Visuals, embedded fonts, vector icons
                ├── worker.rs              # Serialized background HID/ISP thread & non-blocking rfd portal helpers
                ├── widgets/
                │   ├── mod.rs
                │   ├── chrome.rs          # Shared UI primitives (section_card, pill_button, segmented_toggle, status_badge, step_bar)
                │   ├── keyboard_canvas.rs # Custom Painter split keyboard canvas (hover, select, drag-paint, auto-contrast LED glow)
                │   ├── smart_wheel.rs     # Custom Painter metallic notched radial dial + 4 color nodes
                │   └── color_picker.rs    # Cached 256×256 HSV color wheel texture + swatches + hex/RGB inputs
                └── views/
                    ├── mod.rs
                    ├── profiles.rs        # Profile library sidebar + at-a-glance overview
                    ├── layout.rs          # Top/Fn remapper + key palette + chords + F13–F24 HID-BPF warning
                    ├── lighting.rs        # 20-effect grid + color wheel + zones + brightness/speed bars
                    ├── wheel.rs           # Smart Wheel radial editor (all 6 modes 0..5) + slot color controls
                    ├── probe.rs           # 6-color LED Hardware Tester batches + automatic 0x12 backup/restore
                    ├── system.rs          # Device & live FW version info, Firmware Update & Recovery card, backup/restore,
                    │                      #   gui.toml skip_apply_confirm toggle, 0x16 hex view, About & embedded License viewer
                    ├── apply_modal.rs     # Routine 5-table Review & Apply diff modal
                    ├── firmware_modal.rs  # Dedicated non-skippable Firmware Flash Confirmation & Locked 1,024-Page Progress Modal
                    └── setup_modal.rs     # Native Linux Setup Checklist modal (8006/7040 USB, udev, HID-BPF + Copy + Re-check)
```

### 1.2 Crate & Python Dependency Matrix (Option B Audited Pure-Rust Crates — Zero Hand-Rolled Crypto or Container Parsers)

**`c989m-core/Cargo.toml` (lean, zero UI deps, `#![forbid(unsafe_code)]`, zero OpenSSL, zero C container dependencies):**
- `hidapi = { version = "2.6", default-features = false, features = ["linux-static-hidraw"] }` under `[target.'cfg(target_os = "linux")'.dependencies]` (`hidapi = "2.6"` on non-Linux targets) — statically compiles `hidapi 2.6.7`'s vendored `0.15.0` `linux/hid.c` (`hidraw` + `libudev`) so Ubuntu 24.04 / Debian distros shipping `libhidapi < 0.15.0` (which lack `hid_send_output_report`) link and run cleanly without `libusb` kernel-driver detach conflicts.
- `serde = { version = "1", features = ["derive"] }`, `serde_json = "1"`, `toml = "0.8"` — 100% `c989mctl`-compatible TOML/JSON profile parsing & serialization.
- `thiserror = "2"` — structured error enums (`ProtocolError`, `FirmwareError`, `ValidationError`, `CodecError`, `ProfileError`, `BackupError`, `ProbeError`, `CoreError`).
- `directories = "6"` — XDG config/cache/state directory resolution.
- **Audited Pure-Rust Firmware Ingestion & Hashing Crates (Option B — zero hand-rolled SHA-256, PE32, PKZIP, or Intel HEX parsers):**
  - `object = { version = "0.36", default-features = false, features = ["read_core", "pe"] }` — official `rust-lang` / `gimli-rs` binary reader restricted strictly to PE32/PE32+ headers and `.rsrc` resource directory traversal (`ResourceDirectory`), excluding ELF/Mach-O/COFF-write/DWARF bloat.
  - `zip = { version = "9.10", default-features = false, features = ["deflate-flate2"] }` + `flate2 = { version = "1.1", default-features = false, features = ["rust_backend"] }` — patched pure-Rust ZIP archive reader (`ZipArchive<Cursor<&[u8]>>`, enforcing dual-header name consistency against `CVE-2026-115905`) backed strictly by safe pure-Rust `miniz_oxide` + `crc32fast`, with zero `zlib-rs`, `bzip2-sys`, `zstd-sys`, `openssl`, or C dependencies.
  - `ihex = { version = "3.0", default-features = false }` — pure-Rust Intel HEX (`I32HEX`) record parser applied over a `0x00`-prefilled `[0u8; 65_536]` buffer.
  - `sha2 = { version = "0.10", default-features = false }` — official `RustCrypto` NCC-Group-audited SHA-256 implementation (used by `cargo` itself), with zero OpenSSL or C dependencies.
- **One-Time Wave F0 Lockfile Update → 100% Offline `--locked` Execution Waves:**
  - Wave F0 (`T-F0.1`) runs a one-time `cargo fetch` / `Cargo.lock` update in `rust/` to lock `object`, `zip`, `ihex`, and `sha2`, immediately verifying via `cargo tree --workspace --edges normal,build` that zero OpenSSL, zero new C `-sys` crates, and zero GTK/WebKit dependencies entered the dependency graph.
  - Every subsequent implementation, observer, and packaging wave (`Wave F1`, `Gate F1`, `Wave F2`, `Gate F2`, `Wave F3`) builds and tests **100% offline with `--locked`**.
- Rust `1.89+` standard library `std::fs::File::try_lock` / `File::unlock` wrapped in RAII `HidLockGuard` for advisory cross-process locking.

**`c989m-gui/Cargo.toml` (single Wayland-native binary ~5.4 MiB stripped, zero GTK/Qt/WebKit):**
- `c989m-core = { path = "../c989m-core" }`
- `eframe = { version = "0.33", default-features = false, features = ["glow"] }` + `egui = { version = "0.33", default-features = false }`, with Cargo features `default = ["wayland"]`, `wayland = ["eframe/wayland"]`, and opt-in `x11 = ["eframe/x11"]`.
- `png = { version = "0.18", optional = true }` (`v0.18.1`), gated behind opt-in `screenshot-driver = ["dep:png"]` (fused off in default release builds).
- `rfd = { version = "0.18", default-features = false, features = ["xdg-portal"] }` — native D-Bus `xdg-desktop-portal` file/folder dialogs (`zero` GTK link dependency).
- Built-in `egui::Context::copy_text(...)` for clipboard actions + compile-time `include_bytes!` / `include_str!` for English/UI-subsetted fonts (`Fira Sans` + `DejaVu Sans Mono`) and license texts (`LICENSE` + `rust/assets/fonts/LICENSES.txt`).

**Python `c989m/` + `c989mctl` (100% Python 3.11+ stdlib, zero PyPI dependencies):**
- `c989m/firmware.py` is implemented strictly with Python 3.11+ standard library modules: `struct` (PE32 `.rsrc` headers & LE halfwords), `zipfile` + `io.BytesIO` (in-memory `RT_RCDATA/4011` PKZIP extraction & CRC-32 verification), `hashlib.sha256` (64 KiB digest), `zlib.crc32`, `fcntl` (transaction-spanning `flock`), `signal` (`SIGINT`/`SIGTERM` deferral during ISP erase/program), and `tomllib`.

---

## 2. `c989m-core` & Python `c989m/` Detailed Implementation

### 2.1 Internal `SN32F248B` NOR Flash Map, Runtime Protocol & Advisory Lock (`protocol.rs` & `c989m/protocol.py`)

#### A. Hardware Memory Map Truth (Internal 64 KiB NOR Flash, Zero External SPI Flash)
Disassembly of the Cortex-M0 `04 <op>` dispatcher (`0x3A88..0x3C9F`) and flash page programmer (`0x4734` → `SN_FLASH 0x40062000`) in `v1.82` proves all runtime tables reside **inside the `SN32F248B` MCU's 64 KiB internal NOR flash** (`0x0000..0xFFFF`, `1,024 × 64 B` pages, erased cell value `0x00`), sandwiched between M0 firmware code (`0x0000..0x8FFF` and `0xA6C0..0xE65F`):

| Internal Flash Range | Bytes (`64 B` Pages) | Runtime Op (R / W) | Purpose & Tail Invariant |
| :--- | :--- | :---: | :--- |
| `0x0000..0x8FFF` | `36,864 B` (`576`) | — | Cortex-M0 runtime code, vectors (`0x0000`), Enter-ISP magic (`0x149C`), USB descriptors (`0x5EF2`) |
| `0x9000..0x907F` | `128 B` (`2`) | `0x05` / RO | **Device Info Block:** `40 30 00 00` + LE `vid` (`0c45`) + `pid` (`8006`) + `bcd_version` (`0182`) + `ffff` |
| `0x9080..0x90BF` | `64 B` (`1`) | `0x16` / `0x17` | `settings_0x16.bin` (`0xaa 0x55` @ `0x90BE`, offset `62`) |
| `0x90C0..0x933F` | `640 B` (`10`) | `0x10` / `0x11` | `top_0x10.bin` — Top layer keymap (`0xaa 0x55` @ `0x933E`, offset `638`) |
| `0x9340..0x97BF` | `1,152 B` (`18`) | `0x12` / `0x13` | `lighting_0x12.bin` — 20 presets + 144 per-key LEDs + active record (`0xaa 0x55` @ `0x978E`, offset `1102`) |
| `0x97C0..0xA3FF` | `3,136 B` (`49`) | `0x14` / `0x15` | Hardware Macros region (factory `0x00` + `0xaa 0x55` @ `0xA3FE`; untouched by v1.x) |
| `0xA400..0xA43F` | `64 B` (`1`) | `0x24` / `0x25` | `wheel_0x24.bin` — 4-slot Smart Wheel (`0xaa 0x55` @ `0xA43E`, offset `62`) |
| `0xA440..0xA6BF` | `640 B` (`10`) | `0x26` / `0x27` | `fn_0x26.bin` — Fn layer keymap (`0xaa 0x55` @ `0xA6BE`, offset `638`; **immediately below M0 code at `0xA6C0`!**) |
| `0xA6C0..0xE65F` | `16,288 B` (`254.5`) | — | Upper Cortex-M0 firmware code |
| `0xE660..0xFFFB` | `6,556 B` (`102.4`) | — | Unpopulated flash gap (**must be `0x00`-filled**, matching `SN32F248B` erased NOR state) |
| `0xFFFC..0xFFFF` | `4 B` (end of `#1023`) | — | SONiX `CS1` Code Security option word: `55 55 AA AA` (`0xAAAA5555` LE) |

#### B. Wire Constants, `OP_READ_DEVICE_INFO` (`04 05`), `bcdDevice` & BootROM Discovery

```rust
pub const VID_SONIX: u16 = 0x0C45;
pub const PID_C989M: u16 = 0x8006;
pub const PID_C989M_ALT: u16 = 0x8009;      // Sibling C989 PID accepted in firmware descriptors
pub const PID_SONIX_BOOTROM: u16 = 0x7040;  // Cold-boot SN32F248B Mask-ROM ISP recovery PID
pub const CONFIG_INTERFACE: i32 = 0;        // USB interface if00 (64B Feature Report ID 0x00)
pub const PACKET_SIZE: usize = 64;
pub const PACKET_PACING_MS: u64 = 20;       // Runtime 04 <op> report pacing
pub const OP_READ_DEVICE_INFO: u8 = 0x05;   // Read-only 2-chunk (128 B) Device Info @ 0x9000
pub const DEVICE_INFO_CHUNKS: u8 = 2;
pub const DEVICE_INFO_HEADER: [u8; 4] = [0x40, 0x30, 0x00, 0x00];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceMode {
    /// Normal runtime keyboard firmware (`0c45:8006` `if00`).
    Runtime,
    /// Cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery mode (`0c45:7040` `if00`).
    BootRomRecovery,
}

/// 16-bit Binary-Coded Decimal firmware version (e.g. `0x0182` -> `"1.82"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BcdVersion(pub u16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfoReport {
    /// `04 05` header bytes `[0..4]` (`40 30 00 00`).
    pub header: [u8; 4],
    /// Little-endian Vendor ID at `0x9004..0x9005` (`0x0C45`).
    pub vid: u16,
    /// Little-endian Product ID at `0x9006..0x9007` (`0x8006`).
    pub pid: u16,
    /// Little-endian BCD version at `0x9008..0x9009` (`0x0182` -> `1.82`).
    pub bcd_version: BcdVersion,
    /// Optional USB descriptor `bcdDevice` from `hidapi::DeviceInfo::release_number()` / sysfs.
    pub usb_bcd_device: Option<BcdVersion>,
}
```

- **Runtime Version Query (`SonixDevice::read_device_info` & Python `read_device_info`):**
  1. Execute `open_session()` (`04 18`, retrying once if stale `04 18 00 ff` is returned).
  2. Send `[0x04, 0x05, 0, 0, 0, 0, 0, 0, 0x02, 0...]` (`2` chunks = `128 B` — hard-coded per `SR-1`).
  3. Read 2 × 64-byte Feature Reports (`chunk0`, `chunk1`), then send `04 02 00...` and verify `dev_sum == checksum16(&data128)`.
  4. Validate `chunk0[0..4] == [0x40, 0x30, 0x00, 0x00]`, parse LE `vid` (`chunk0[4..6]`), `pid` (`chunk0[6..8]`), and `bcd_version` (`chunk0[8..10]`, e.g. `[0x82, 0x01]` → `BcdVersion(0x0182)` → `"1.82"`).
  5. Record USB `bcdDevice` (`hidapi::DeviceInfo::release_number()` in Rust; Linux sysfs `../bcdDevice` hex in Python `c989m/protocol.py`) as both a cross-check and a non-HID fallback if `04 05` is unavailable.
  6. Update `MockHidTransport` (`protocol.rs` & Python test double) to serve `OP_READ_DEVICE_INFO` (`0x05`, `2` chunks) returning `[0x40, 0x30, 0x00, 0x00, 0x45, 0x0C, 0x06, 0x80, 0x82, 0x01, 0xFF, 0xFF, 0...]` by default.
- **Dual-PID Discovery (`0c45:8006` Runtime + `0c45:7040` BootROM):**
  - `HidapiTransport::discover()` (and Python `discover_c989m_device()`) scans first for runtime `(0x0C45, 0x8006)` on `if00` (verifying the 79-byte `if00` report descriptor on Linux), and if absent, checks for `(0x0C45, 0x7040)` on `if00` (`UsagePage 0xFF00`, 64-byte Feature Report ID `0x00`), returning `DeviceMode::BootRomRecovery`.
  - When opened in `DeviceMode::BootRomRecovery`, runtime `04 18` table reads/writes are rejected at the type/session boundary so `04 18` packets are never sent to a cold-boot Mask-ROM board.

#### C. Advisory Lock Precedence, `C989M_LOCK_HELD=1` & Transaction-Spanning `HidLockGuard` (`SR-11`)
- **Canonical Lock Path Precedence (shared across Rust, Python, and `hypr/c989m-hook.sh`):**
  1. `$C989M_LOCK_FILE` (if set and non-empty)
  2. `$XDG_RUNTIME_DIR/c989mctl.lock` (if `$XDG_RUNTIME_DIR` is set and non-empty)
  3. `/tmp/c989mctl-<euid>.lock` (per-UID fallback; refuses symlinks and enforces regular file mode `0600`)
- **`C989M_LOCK_HELD=1` & Transaction-Spanning Lock Support (`SR-11`):**
  - Both Python `hid_lock()` and Rust `HidLockGuard` check `std::env::var("C989M_LOCK_HELD").as_deref() == Ok("1")`; when set, per-call lock acquisition is a no-op because an outer wrapper (e.g. `hypr/c989m-hook.sh`) already holds the `flock`.
  - For full-chip firmware updates (`SR-11`), the outer update coordinator acquires `HidLockGuard::acquire(&lock_path, timeout)` **once at Stage 2** and passes `HidapiTransport::with_held_lock(...)` (in Python: a re-entrant held flag on `hid_lock`) into both the pre-flash 5-table backup (`Stage 3`) and the post-reboot re-opened `0c45:8006` 5-table restore (`Stage 10`). This keeps the **exact same `flock` file descriptor continuously locked across USB re-enumeration** without ever dropping the lock or deadlocking on inner `read_table`/`write_table` transactions.

---

### 2.2 Firmware Container Parser, Validator & `SN32F248B` ISP Engine (`firmware.rs` & `c989m/firmware.py`)

#### A. In-Memory PE32 `.rsrc` + PKZIP Extractor (`parse_firmware_bytes`)
Auto-detects input container format with **zero external processes (`wine`, `7z`, `wrestool`) and zero temporary files**:
- Leading `b"MZ"` → `FirmwareContainerFormat::Pe32Exe`
- Leading `:` (after optional UTF-8 BOM / ASCII whitespace) → `FirmwareContainerFormat::IntelHex`
- Exact `65,536` bytes (`0x10000`) → `FirmwareContainerFormat::RawBin`

**PE32 `.rsrc` → PKZIP Traversal (`object` + `zip` in `c989m-core`, Python stdlib `struct` + `zipfile` in `c989m/firmware.py`):**
1. **PE32 / PE32+ Resource Directory Lookup:**
   - **Rust (`c989m-core` via `object` with `features = ["read_core", "pe"]`):** Parse `raw` via `object::read::pe::PeFile32::parse(raw)` (falling back to `PeFile64::parse(raw)` if PE32+ `0x020B`), extract `data_directories().resource_directory(raw, &section_table)?`, and traverse the 3-level `ResourceDirectory` (`Type == 10` `RT_RCDATA` → `Name/ID` → first `Language` `ImageResourceDataEntry` mapped via `data_entry.data(raw, &section_table)`):
     - Locate resource **`RT_RCDATA / 4012`** (`0x0FAC`, 1-byte encryption flag) and **`RT_RCDATA / 4011`** (`0x0FAB`, embedded PKZIP archive).
   - **Python (`c989m/firmware.py` via stdlib `struct`):** Bounds-checked `MZ` (`e_lfanew` at `0x3C`) → `PE\0\0` → Optional Header (`0x010B` PE32 `DataDirectory[2]` at `+96`, `0x020B` PE32+ at `+112`) → `IMAGE_SECTION_HEADER` RVA mapper → 3-level `.rsrc` directory lookup of `RT_RCDATA / 4012` and `RT_RCDATA / 4011` (keeping `c989mctl` 100% zero-PyPI).
2. **Unencrypted Guard (`RT_RCDATA/4012`):** Require `flag_slice.first() == Some(&0x00)` (`m_bEnableEncryption == 0`); if non-zero, abort with `FirmwareError::EncryptedContainer`.
3. **In-Memory PKZIP Extraction (`RT_RCDATA/4011`, `PK\x03\x04`):**
   - **Rust (`c989m-core` via `zip` with `features = ["deflate"]`):** Open `zip::ZipArchive::new(std::io::Cursor::new(zip_slice))`, normalize archive member paths (`\` → `/`, ASCII case-insensitive), reject encrypted entries or entries whose declared/read uncompressed size exceeds `4 MiB` (`entry.take(4 * 1024 * 1024 + 1).read_to_end(&mut out)`), and rely on `zip`'s built-in IEEE 802.3 CRC-32 verification (`crc32fast`) + DEFLATE (`flate2`/`miniz_oxide`) decompression.
   - **Python (`c989m/firmware.py` via stdlib `zipfile`):** Open `zipfile.ZipFile(io.BytesIO(zip_bytes))` enforcing the identical `4 MiB` per-entry uncompressed bound and built-in CRC-32 verification.
   - Extract and decode `Settings\UISettings.ini` (UTF-16LE with `FF FE` BOM, fallback UTF-8) to read `ChipName` (`SN32F24xB`), `CheckDeviceCmd` (`AA42895AFF7162CC`), and `[SpecialPID]` `FWName` (defaulting to `Settings\FWFiles\SN32F240B_32.hex`), then decode that `.hex` entry via `decode_i32hex_64k`.

#### B. `0x00`-Gap-Fill I32HEX Decoder (`decode_i32hex_64k`)
- **Mandatory `0x00` Pre-Fill (`SN32F248B` Erased NOR Quirk):**
  - Pre-allocate `let mut buf = [0x00u8; 65_536];` (`bytearray(65536)` in Python) — **NEVER `0xFF`**! Erased `SN32F248B` NOR cells physically read `0x00`, and `C989_FW_Upgrade_V1.82.exe` (`0x0041B297`) explicitly `memset`s `0x00` across `0x0000..0xFFFF` (leaving unpopulated `0xE660..0xFFFB` as `0x00`; `0xFF` fill produces invalid checksum `0x6B87` instead of `0x7855`).
- **Record Rules (`ihex::Reader` in `c989m-core`, stdlib record parser in `c989m/firmware.py`):**
  - **Rust (`c989m-core`):** Iterate `ihex::Reader::new(hex_text)` (validating `:` framing, byte counts, and two's-complement line checksums with zero hand-rolled hex lexer code). Python (`c989m/firmware.py`) enforces the exact same `:` prefix, byte-count, and `(sum(record_bytes) & 0xFF) == 0` line checksum check in stdlib.
  - Apply parsed records identically in both languages:
    - `Data { offset, value }` (`0x00`): `abs_addr = ((upper_linear as usize) << 16) + usize::from(offset)`. Reject `abs_addr + value.len() > 65_536` (`FirmwareError::HexAddressOverflow`) or data records appearing after `EndOfFile`.
    - `EndOfFile` (`0x01`): set `seen_eof = true`.
    - `ExtendedLinearAddress(ela)` (`0x04`): update `upper_linear = ela`.
    - `StartLinearAddress(sla)` (`0x05`, e.g. `0x000000C1` in `v1.82`): record `start_linear_address = Some(sla)`.
  - Reject legacy segment record types (`ExtendedSegmentAddress` `0x02`, `StartSegmentAddress` `0x03`), empty files with zero data records, or missing `EndOfFile` (`0x01`).

#### C. Halfword Checksum, Audited `sha2::Sha256` & `SR-7` Structural/Authenticity Validator

```rust
pub const FIRMWARE_IMAGE_SIZE: usize = 65_536; // 64 KiB = 1,024 × 64 B pages
pub const OEM_ENTER_ISP_MAGIC: [u8; 8] = [0xAA, 0x42, 0x89, 0x5A, 0xFF, 0x71, 0x62, 0xCC];
pub const SONIX_CS1_FOOTER_LE: [u8; 4] = [0x55, 0x55, 0xAA, 0xAA]; // 0xAAAA5555 @ 0xFFFC..0xFFFF
pub const FACTORY_TABLE_TAIL_OFFSETS: [usize; 6] = [
    0x90BE, // settings_0x16 tail
    0x933E, // top_0x10 tail
    0x978E, // lighting_0x12 active record tail
    0xA3FE, // hardware macros 0x14 tail
    0xA43E, // wheel_0x24 tail
    0xA6BE, // fn_0x26 tail
];

/// SONiX Mask-ROM 16-bit little-endian HALFWORD wrapping sum across all 32,768 words (64 KiB).
/// Verified vector for C989M v1.82 (0x00 gap fill): `0x7855` (NOT 8-bit byte sum!).
pub fn halfword_checksum16(image: &[u8; FIRMWARE_IMAGE_SIZE]) -> u16 {
    image.chunks_exact(2).fold(0u16, |acc, pair| {
        acc.wrapping_add(u16::from_le_bytes([pair[0], pair[1]]))
    })
}
```

- **SHA-256 (`sha256_hex`):** Computed via official `RustCrypto` `sha2::Sha256::digest(image)` in `c989m-core` (`version = "0.10", default-features = false` — zero hand-rolled crypto, zero OpenSSL) and `hashlib.sha256(image).hexdigest()` in Python `c989m/firmware.py`. Verified `v1.82` 64 KiB (`0x00`-filled) SHA-256: `f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d`.
- **`validate_firmware_image(image: &[u8], allow_custom_firmware: bool) -> FirmwareInspection` (`SR-7`):**
  1. **Exact Size (`SR-7.1`):** `image.len() == 65_536`.
  2. **ARMv6-M Vector Table (`SR-7.2`):** `initial_sp = u32::from_le_bytes(image[0..4])` satisfies `(initial_sp & 0b11) == 0 && (0x2000_0100..=0x2000_2000).contains(&initial_sp)` (`0x20001658` in `v1.82`); `reset_handler = u32::from_le_bytes(image[4..8])` satisfies `(reset_handler & 1) == 1 && (0x0000_00C1..=0x0000_FFFB).contains(&reset_handler)` (`0x00005B41` in `v1.82`).
  3. **Embedded C989M USB Device Descriptor (`SR-7.3`):** Scan `image` for an 18-byte USB Device Descriptor `[0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40, 0x45, 0x0C, pid_lo, pid_hi, bcd_lo, bcd_hi, ...]` where `VID == 0x0C45` and `PID` is `0x8006` or `0x8009` (`0x5EF2..0x5F03` in `v1.82`, yielding `bcdDevice = 0x0182`), cross-checking `0x9000..0x900A` (`40 30 00 00 45 0C ...`) when present.
  4. **Embedded OEM Enter-ISP Magic (`SR-7.4`):** Require `OEM_ENTER_ISP_MAGIC` (`AA 42 89 5A FF 71 62 CC`) somewhere in code space (`0x149C..0x14A3` in `v1.82`) so flashing can never lock out future software-triggered ISP updates.
  5. **Factory Config Table `aa 55` Tails (`SR-7.5`):** Require `[image[off], image[off + 1]] == [0xAA, 0x55]` at all 6 `FACTORY_TABLE_TAIL_OFFSETS` (`0x90BE`, `0x933E`, `0x978E`, `0xA3FE`, `0xA43E`, `0xA6BE`) unless `allow_custom_firmware == true` (CLI `--allow-custom-firmware` only; never exposed as a GUI footgun).
  6. **SONiX `CS1` Security Footer (`SR-7.6`):** Require `image[0xFFFC..0x10000] == [0x55, 0x55, 0xAA, 0xAA]`.

#### D. `SonixIspDevice`, `MockIspTransport` & 6-Step Mask-ROM ISP Wire Engine

```rust
pub const ISP_BOOTROM_ACK: u32 = 0xFAFA_FAFA;
pub const ISP_CHIP_ID_SN32F248B: u32 = 0x0000_0320;
pub const ISP_SECURITY_LOCKED_MP: u16 = 0xAA55; // Forbidden MP-locked state
pub const ISP_SECURITY_CS1_CMD: u16 = 0x5A5A;   // CodeSecurity = 1
pub const ISP_FLASH_PAGE_COUNT: u16 = 0x0400;   // 1,024 × 64 B pages
pub const ISP_PAGE_PACING_MS: u64 = 8;          // >= 8 ms post-write delay per 64 B chunk

pub trait IspTransport: Send {
    /// Current attachment mode (`Runtime` 0c45:8006 or `BootRomRecovery` 0c45:7040).
    fn initial_mode(&self) -> DeviceMode;
    /// Send a 64-byte Feature Report (Report ID `0x00`) and sleep `post_delay`.
    fn send_isp_feature(&mut self, data64: &[u8; 64], post_delay: Duration) -> Result<(), FirmwareError>;
    /// Read a 64-byte Feature Report (Report ID `0x00`) with erase-safe timeout support.
    fn get_isp_feature(&mut self, timeout: Duration) -> Result<[u8; 64], FirmwareError>;
    /// Re-open `0c45:7040` only if the kernel dropped the `0c45:8006` handle after Enter-ISP.
    fn reopen_bootrom_if_needed(&mut self) -> Result<(), FirmwareError>;
}
```

**Exact 6-Step `SonixIspDevice` Sequence (inside the 10-stage `DESIGN.md §2.4` pipeline, holding `HidLockGuard` continuously from pre-flash backup through post-reboot 5-table restore):**
1. **Hot Enter-ISP (`0c45:8006` Runtime) or Cold Start (`0c45:7040` BootROM):**
   - If `Runtime`: after `SR-9` reads, `SR-3`-validates, and `fsync`-persists all 5 user tables to `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<timestamp>/` (`backup::write_atomic_fw_backup`), transmit `[0xAA, 0x42, 0x89, 0x5A, 0xFF, 0x71, 0x62, 0xCC, 0...]` on `if00` and wait `25 ms` (`10..50 ms`). The C989M EP0 ISR (`0x1322` → `0x014C`) executes **`bx 0x1FFF0301`** into the `SN32F248B` Mask-ROM **in-place without USB re-enumeration**; continue on the same `if00` handle (calling `reopen_bootrom_if_needed()` only if `send_isp_feature` sees `ENODEV`/`EPIPE`).
   - If `BootRomRecovery` (`0c45:7040`): skip runtime backup and `AA 42 89 5A...`; pre-validate optional `restore_from` backup folder (`SR-3`) and begin directly at ISP `0x01`.
2. **ISP Step 1 — `0x01` Handshake & Chip-ID Gate (`SR-8.2`):**
   - TX `[0x01, 0xAA, 0x55, 0x00, 0...]` (`10 ms` delay) → RX `GET_REPORT`.
   - Require echo `rx[0..4] == [0x01, 0xAA, 0x55, 0x00]`, ACK `u32::from_le_bytes(rx[4..8]) == 0xFAFA_FAFA`, Chip ID `u32::from_le_bytes(rx[8..12]) == 0x0000_0320`, and `u16::from_le_bytes(rx[14..16]) != 0xAA55`. Capture `code_opt = [rx[12], rx[13]]`. Abort before any erase on mismatch.
3. **ISP Step 2 — `0x03` Preserve `CodeOption` + Set `CS1` (`0x5A5A`):**
   - Sleep `20 ms`, then TX `[0x03, 0xAA, 0x55, 0x00, code_opt[0], code_opt[1], 0x5A, 0x5A, 0...]` (`SET_REPORT` only — **no `GET_REPORT`**).
4. **ISP Step 3 — `0x05` Unlock, Mass-Erase 64 KiB & Arm `1,024` Pages:**
   - TX `[0x05, 0xAA, 0x55, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0...]` (`start = 0`, `count = 0x0400`), wait `>= 10 ms` (`timeout = 5,000 ms` for flash erase), RX `GET_REPORT` requiring `rx[0..8] == [0x05, 0xAA, 0x55, 0x00, 0xFA, 0xFA, 0xFA, 0xFA]`.
5. **ISP Step 4 — Stream `1,024 × 64 B` Raw Pages (`>= 8 ms` Pacing + Progress Callback):**
   - For `page in 0..1024`: TX raw `image[page * 64 .. (page + 1) * 64]` (no opcode prefix inside data chunks) with `Duration::from_millis(8)` post-write pacing on every page (`0..=1023`, zero intermediate `GET_REPORT`), invoking `on_progress(FirmwarePhase::Programming, page + 1, 1024)`.
6. **ISP Step 5 — Pre-`0x07` Halfword Checksum Gate (`SR-10`) & Step 6 (`0x07` Reboot + Restore):**
   - Issue single completion `GET_REPORT` (**no `0x06` command exists on `SN32F2xx`**), require `rx[0..8] == [0x05, 0xAA, 0x55, 0x00, 0xFA, 0xFA, 0xFA, 0xFA]` and `u16::from_le_bytes([rx[8], rx[9]]) == expected_halfword_checksum` (`0x7855` for `v1.82`).
   - **Hold-in-BootROM Rule (`SR-10`):** On any transfer failure or checksum mismatch after `0x05`, **return `FirmwareError::HeldInBootRom` WITHOUT sending `0x07`** so the MCU remains live in Mask-ROM ISP mode for immediate retry!
   - When checksum matches: TX `[0x07, 0xAA, 0x55, 0x00, 0...]` (`SET_REPORT` only, no RX), close ISP handle while keeping `HidLockGuard` held, sleep `500 ms`, poll up to `10 s` (`250 ms` interval) for `0c45:8006` (`if00`), verify live firmware version via `04 05` / `bcdDevice`, and automatically restore all 5 backed-up tables via the 5-gate `write_table(..., verify_readback = true)` pipeline (unless `factory_defaults == true`, or cold-boot without `restore_from`).

**`MockIspTransport` (Deterministic Wire-Accurate ISP Simulator):**
- Simulates both hot `0c45:8006` (`AA 42 89 5A FF 71 62 CC` → in-place Mask-ROM transition) and cold `0c45:7040` start, validates exact packet headers/order (`0x01` → `0x03` → `0x05` → `1,024` raw 64 B chunks → completion `GET_REPORT` computing real `halfword_checksum16` over the received 64 KiB buffer → `0x07` rebooting simulated `MockHidTransport` with the factory tables embedded at `0x9080..0xA6BF` of the newly flashed image), and provides injectable fault toggles (`wrong_chip_id`, `locked_security_aa55`, `erase_nack`, `fail_at_chunk`, `corrupt_completion_checksum`, `reenum_timeout`) for 100% offline testing.

---

### 2.3 Validation, Simplified 114-Key Matrix, LED Hardware Tester, Single-Unit Provenance & `fsync` Backups

- **`validation.rs` & `codec.rs` (Smart Wheel `0..5`):** Enforces all 5 table structural rules (`640`, `1152`, `64`, `64`, `640` bytes; `0xaa 0x55` tails; lighting presets `0..19` + chunk 17, zero padding `320..512` & `1104..1152`, per-key `0x80` prefixes) and all **6 Smart Wheel functions (`0..=5`)**: `0` `Volume` (`"volume"`), `1` `TaskSwitcher` (`"task"`), `2` `VerticalScroll` (`"scroll"`), `3` `DisplayBrightness` (`"brightness"`), `4` `HorizontalScroll` (`"hscroll"`), and `5` `KeyboardBacklight` (`"backlight"`).
- **`keymap.rs` & `c989m/keymap.py` (Simplified `SlotInfo` — Zero `VerificationStatus` Scaffolding):**
  - Purge `VerificationStatus` (`Verified`, `Inferred`, `Corroborated`), `keymap_status`, `led_status`, `keymap_note`, `led_note`, `VALID_STATUSES`, `KEYMAP_SLOT_STATUS`, `LED_SLOT_STATUS`, and `--status verified|inferred` across `c989m-core/src/{lib,keymap}.rs` and `c989m/keymap.py`.
  - Each `SlotInfo` record covering the 114 physical keys in the 18-column row stride (`0..158` keymap, `0..143` per-key LED, including non-obvious coordinates `KP_7..KP_9 = 50..52`, `BACKSLASH = 67`, `ENTER = 85`, `LEFT..RIGHT = 99..102`) is simply:
    ```rust
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SlotInfo {
        pub slot: u8,
        pub name: &'static str,
        pub row: u8,
        pub col: u8,
        pub section: &'static str,
        pub aliases: &'static [&'static str],
    }
    ```
    mirrored 1:1 in Python (`SlotInfo(slot, name, row, col, section, aliases=())`, with `c989mctl keys` supporting `--kind`, `--grid`, and `--lookup`).
- **`probe.rs` & `c989m/probe.py` (6-Color LED Hardware Tester):**
  - Strip `ProbeGroup::Uncertain`, `ProbeGroup::Inferred`, `ProbeEntry::{status, note}`, `only_inferred` parameters, and CLI `--only-inferred` / `"uncertain"` / `"inferred"` groups.
  - `ProbeGroup` (`ProbeGroup::ALL: [Self; 12]`) and `PROBE_GROUPS` expose strictly the **12 physical groups** (`Macros`, `Nav`, `Numpad`, `Bottom`, `Row0`..`Row6`, `All`, defaulting `--group` to `"numpad"` when `--slots` is omitted), lighting up to 6 keys per batch (`RED`, `GREEN`, `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`) after writing an atomic `0x12` recovery backup (`~/.cache/c989m/probe-restore-0x12.bin`).
- **Single-Unit Hardware Provenance & Module-Comment Mandate (*Works On My Machine / YMMV*):**
  - Place concise module/header comments in all hardware-touching files and constant blocks — **`protocol`** (`c989m-core/src/protocol.rs`, `c989m/protocol.py`), **`firmware`** (`c989m-core/src/firmware.rs`, `c989m/firmware.py`), **`keymap`** (`c989m-core/src/keymap.rs`, `c989m/keymap.py`), **`layout`** (`c989m-core/src/layout.rs`), **`bpf/`** (`bpf/0010-CloudNine__C989M.bpf.c`), and **`udev/`** (`udev/70-c989m.rules`) — documenting that all runtime opcodes, flash offsets (`0x9000..0xA6BF`), 114-key matrix coordinates, and `SN32F248B` ISP sequences were proven on a single retail Cloud Nine C989M unit (`0c45:8006`, firmware `1.82.0.0`), while other production batches or sibling PIDs (`0c45:8009`) have not been hardware-tested by the author.
- **`backup.rs` (`write_atomic_fw_backup`, `SR-9`):** Writes all 5 validated `.bin` tables into `${XDG_STATE_HOME:-~/.local/state}/c989m/fw-backups/<YYYYMMDD-HHMMSS>/` using sibling temp files + `File::sync_all()` (`fsync`) + atomic `fs::rename`, followed by `File::open(&backup_dir)?.sync_all()` on Unix so directory metadata and all 5 table payloads are guaranteed durable on disk before a single ISP byte is transmitted.

---

### 2.4 Linux Read-Only Diagnostics & `udev/70-c989m.rules` (`diagnostics.rs`)

**`udev/70-c989m.rules` (Grants non-root `uaccess` on `if00` for both runtime `0c45:8006` and Mask-ROM ISP recovery `0c45:7040`):**
```udev
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="8006", ENV{C989M_HIDRAW}="1"
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="7040", ENV{C989M_HIDRAW}="1"
SUBSYSTEM=="hidraw", ENV{C989M_HIDRAW}=="1", ATTRS{bInterfaceNumber}=="00", TAG+="uaccess"
```

**`diagnostics.rs` Extensions (`#[cfg(target_os = "linux")]` + non-Linux stub):**
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsbPresence {
    /// Normal runtime keyboard enumerated (`0c45:8006`).
    Runtime8006,
    /// Cold-boot SONiX Mask-ROM ISP recovery device enumerated (`0c45:7040`).
    BootRom7040,
    /// Neither runtime nor BootROM PID detected on USB/HID.
    Missing,
}
```
- `HostDiagnostics` adds `pub usb_mode: UsbPresence`:
  1. **USB Enumeration Check:** `Runtime8006` → `CheckStatus::Ok`; `BootRom7040` → `CheckStatus::Warning` (*"Keyboard detected in SONiX Mask-ROM ISP Recovery Mode (`0c45:7040`) — open System → Firmware Update & Recovery"*); `Missing` → `CheckStatus::Error`.
  2. **Non-Root `hidraw` & BootROM `udev` Rule Check:** Verifies `OpenOptions::new().read(true).write(true).open("/dev/hidrawX")` on the active `if00` node (`0c45:8006` or `0c45:7040`) **and** inspects `/etc/udev/rules.d/70-c989m.rules` (when present) to warn (`CheckStatus::Warning`) if an older v1 rule covers `8006` without `7040`. Updates `UDEV_FIX_CMD` to write all 3 rules (`8006` + `7040` + `bInterfaceNumber=="00" TAG+="uaccess"`) and reload `udevadm`.
  3. **`F13`–`F24` HID-BPF Check:** Inspects `0c45:8006` 79-byte `report_descriptor` (`[59..62] == [0x2A, 0xFF, 0x00]` → `Ok`; `[0x2A, 0x65, 0x00]` → `Warning`); returns `CheckStatus::NotApplicable` while `usb_mode == UsbPresence::BootRom7040`.

---

## 3. `c989m-gui` & `c989mctl` Detailed Implementation

### 3.1 Python CLI Firmware Commands (`c989m/cli.py` & `c989m/firmware.py`)

- **`c989mctl status`:**
  - In runtime mode (`0c45:8006`), queries `read_device_info()` (`04 05` + sysfs `bcdDevice` fallback) and prints `Firmware: 1.82 (BCD 0x0182)` above the `Lighting`, `Smart Wheel`, `Top Layer`, and `Fn Layer` lines.
  - If `0c45:8006` is absent and `0c45:7040` (`if00`) is present, prints `Status: SONiX SN32F248B Mask-ROM ISP Recovery Mode (0c45:7040)` and exact recovery instructions (`c989mctl firmware update <C989_FW_Upgrade_V1.82.exe>`) instead of failing with `"Device not found"`.
- **`c989mctl firmware` Subcommands (`register_subcommand` in `c989m/firmware.py`):**
  1. `c989mctl firmware version [--json]`: Queries and prints live `04 05` Device Info (`VID`, `PID`, `BCD` version `1.82`) + USB `bcdDevice`, or reports `0c45:7040` BootROM Recovery Mode.
  2. `c989mctl firmware inspect <FILE> [--allow-custom-firmware] [--json]`: 100% offline (zero USB I/O, zero `hid_lock`); parses `.exe` / `.hex` / `.bin`, prints container format & member name, MCU (`SN32F248B`), BCD version (`1.82`), `0x00`-filled 64 KiB SHA-256, 16-bit LE halfword checksum (`0x7855`), and individual `SR-7` check statuses (exiting `1` if `SR-7` fails).
  3. `c989mctl firmware update <FILE> [--dry-run] [--factory-defaults] [--restore-from <DIR>] [--allow-custom-firmware] [--yes]`:
     - `--dry-run`: Executes full `SR-7` image validation + live USB mode probe + live 5-table read & `SR-3` validation (or `--restore-from <DIR>` validation in `0c45:7040` mode), prints the complete step-by-step plan, and exits `0` with **zero disk writes and zero ISP packets**.
     - Interactive TTY confirmation prompt unless `--yes` is supplied (refuses non-interactive stdin without `--yes`).
     - Holds `hid_lock` continuously across backup → ISP → reboot → restore (`SR-11`) and wraps critical erase/program steps (`0x05` through Step 5 checksum verification) in a `DeferSignals(signal.SIGINT, signal.SIGTERM)` context manager that defers termination until the Mask-ROM verification boundary completes.

### 3.2 `c989m-gui` CLI Flags (`--licenses`) & 9-Frame Screenshot Driver (`main.rs` & `app.rs`)

- **Self-Contained `--licenses` Flag (`main.rs`):**
  - Extend `CliOutcome` with `CliOutcome::Licenses` (`-L` / `--licenses`, documented in `--help`).
  - Embed both license files at compile time:
    ```rust
    pub const EMBEDDED_MIT_LICENSE: &str = include_str!("../../../../LICENSE");
    pub const EMBEDDED_FONT_LICENSES: &str = include_str!("../../../assets/fonts/LICENSES.txt");
    ```
  - Running `c989m-gui --licenses` prints the full project MIT license and the full `Fira Sans` (`SIL OFL-1.1`) + `DejaVu Sans Mono` (`Bitstream Vera / Arev`) notices to stdout and returns `ExitCode::SUCCESS` (`0`) immediately without initializing Wayland/X11/OpenGL (satisfying `OFL-1.1` Condition 2 for single-file binary distribution).
- **9 Deterministic Screenshots (`--screenshot-dir <dir>` in `app.rs`):**
  - Extend `ScreenshotStep::ALL` from 8 to **9 deterministic frames** (`1280 × 800`, `SETTLE_FRAMES = 3`, saved via `png 0.18`):
    1. `profiles.png`
    2. `layout.png`
    3. `lighting.png`
    4. `wheel.png`
    5. `probe.png`
    6. `system.png` (includes live/demo `v1.82` firmware row, **Firmware Update & Recovery** card, `gui.toml` *Confirm before flashing* checkbox, and **View MIT & Font Licenses** action)
    7. `apply_modal.png`
    8. `firmware_modal.png` *(new — pre-populated verified `v1.82` / `0x7855` Firmware Flash Confirmation & Progress Modal in Demo simulation preview)*
    9. `setup_modal.png`

### 3.3 Worker Protocol, `AppState` & Unidirectional `UiAction` Extensions (`worker.rs` & `state.rs`)

All internal enums maintain **100% exhaustive `match` handling** (zero catch-all `_ => {}` arms per `RUST_BLUEPRINT.md §2`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionMode {
    Connecting,
    Live,             // Runtime 0c45:8006 (if00)
    BootRomRecovery,  // Cold-boot SONiX SN32F248B Mask-ROM ISP 0c45:7040 (if00)
    Demo,             // Offline MemoryDevice + MockIspTransport
    Disconnected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareInfo {
    pub bcd_version: BcdVersion,         // e.g. BcdVersion(0x0182) -> "1.82"
    pub usb_bcd: Option<BcdVersion>,
    pub vid: u16,
    pub pid: u16,
}

#[derive(Debug, Clone)]
pub struct StagedFirmwarePackage {
    pub path: PathBuf,
    pub inspection: FirmwareInspection,
    pub image: Option<Arc<[u8; 65_536]>>, // Some(_) iff inspection.valid == true
}

#[derive(Debug, Clone)]
pub enum FirmwareFlashState {
    Idle,
    Confirming,
    Running {
        phase: FirmwarePhase,
        page: usize,
        total_pages: usize,
        backup_dir: Option<PathBuf>,
        started_at: Instant,
    },
    HeldInBootRom {
        expected_checksum: u16,
        actual_checksum: Option<u16>,
        detail: String,
        backup_dir: Option<PathBuf>,
    },
    Completed(FirmwareUpdateReport),
}
```

- **`DialogResult` (`worker.rs`) additions:**
  - `FirmwareFile(PathBuf)` (native `rfd` file filter: `Firmware (*.exe, *.hex, *.bin)`)
  - `FirmwareRestoreDir(PathBuf)` (optional backup directory picker in `BootRomRecovery` mode)
- **`WorkerCmd` (`worker.rs`) additions:**
  - `InspectFirmware { path: PathBuf }` — reads file and runs `c989m_core::firmware::inspect_firmware_bytes(..., allow_custom_firmware: false)` off the UI thread.
  - `StartFirmwareUpdate { path: PathBuf, image: Arc<[u8; 65_536]>, expected_checksum: u16, preserve_config: bool, restore_from: Option<PathBuf> }` — runs the 10-stage ISP pipeline against `HidapiTransport` (`Live` / `BootRomRecovery`) or simulates all 10 stages safely against `MockIspTransport` + `MemoryDevice` in `Demo` mode.
  - `RetryBootRomFlash { image: Arc<[u8; 65_536]>, expected_checksum: u16, preserve_config: bool, backup_dir: Option<PathBuf> }` — retries directly from ISP `0x01`/`0x05` when `SR-10` holds the MCU in Mask-ROM ISP mode.
- **`WorkerEvent` (`worker.rs`) additions:**
  - `Connected` carries `firmware: Option<FirmwareInfo>` (`Some(v1.82)` in `Demo` and runtime `Live`, `None` when `mode == ConnectionMode::BootRomRecovery`, which automatically switches `state.active_tab = NavTab::System`).
  - `FirmwareInspected { path: PathBuf, result: Result<(FirmwareInspection, Option<Arc<[u8; 65_536]>>), String> }`
  - `FirmwarePhaseProgress { phase: FirmwarePhase, page: usize, total_pages: usize, backup_dir: Option<PathBuf> }`
  - `FirmwareHeldInBootRom { expected_checksum: u16, actual_checksum: Option<u16>, detail: String, backup_dir: Option<PathBuf> }`
  - `FirmwareCompleted { report: FirmwareUpdateReport, tables: DeviceTables, firmware: Option<FirmwareInfo> }`
- **`AppEffect` & `UiAction` (`state.rs`) additions:**
  - `AppEffect::{OpenFirmwareFileDialog, OpenFirmwareRestoreDirDialog}`
  - `UiAction::{RequestSelectFirmwareFile, ClearStagedFirmware, SetFirmwarePreserveConfig(bool), RequestSelectFirmwareRestoreDir, ClearFirmwareRestoreDir, OpenFirmwareModal, CloseFirmwareModal, ConfirmStartFirmwareUpdate, RetryFirmwareInBootRom, SetShowLicenseModal(bool)}`
- **`GuiPrefs` (`~/.config/c989m/gui.toml`):** Preserves atomic `skip_apply_confirm` and `verify_readback` persistence for routine 5-table `Apply` writes, while **never** bypassing `FirmwareFlashState::Confirming`.

### 3.4 System View, Firmware Flash Modal & License Viewer (`views/system.rs`, `views/firmware_modal.rs`, `app.rs`)

- **`views/system.rs`:**
  1. **Device Identity & Connection Card:** Displays `Controller MCU: SONiX SN32F248B (64 KiB Internal NOR)`, dynamic `USB VID:PID` (`0c45:8006 (if00)` or amber `0c45:7040 (BootROM ISP Recovery)`), and **Firmware Version** (`v1.82 · BCD 0x0182` in `Live`/`Demo`; `Unprogrammed / Mask-ROM Bootloader` in `BootRomRecovery`), alongside `Live Hardware` / `Offline Demo` toggle, **[Re-read Device]**, **[Open Setup Checklist]**, and `☑ Confirm before flashing (Review & Apply modal)` (`skip_apply_confirm`).
  2. **Firmware Update & Recovery Card:**
     - **[Select Firmware File…]** (`*.exe`, `*.hex`, `*.bin`) + **[Clear]** when loaded.
     - **Offline Pre-Flight Inspection Panel:** Renders status badge (`Verified C989M Firmware` in `#34D399` green vs `Blocked · Invalid Image` in `#F87171` red), container/member source (`PE32 RT_RCDATA/4011 → SN32F240B_32.hex`), target MCU (`SN32F248B`), embedded version (`v1.82`), 16-bit LE halfword checksum (`0x7855`), `0x00`-filled SHA-256 prefix (`f1ab212d…`), and any `SR-7` failure reasons.
     - **Configuration Preservation Controls:** In `Live` / `Demo`, `☑ Preserve keymaps, lighting & Smart Wheel` (**default ON**; unchecking opts into `factory_defaults` while still writing the pre-flash disk backup per `SR-9`). In `BootRomRecovery` (`0c45:7040`), offers optional **[Restore Backup Folder After Recovery…]** (pre-selecting the newest `~/.local/state/c989m/fw-backups/<ts>/` snapshot if available).
     - **Primary Action CTA:** **[Update Firmware…]** (`Live`), **[Recover Keyboard Firmware…]** (`BootRomRecovery`), or **[Simulate Firmware Update…]** (`Demo`), opening `views/firmware_modal.rs` (disabled if `SR-7` failed or `state.is_busy()`).
  3. **About Card & Embedded License Viewer:** Displays app version (`env!("CARGO_PKG_VERSION")`), MIT & font summary, and **[View MIT & Font Licenses]** (`UiAction::SetShowLicenseModal(true)`), opening a clean scrollable monospace viewer rendering `EMBEDDED_MIT_LICENSE` + `EMBEDDED_FONT_LICENSES` directly from the binary with **[Copy All]** and **[Close]**.
- **`views/firmware_modal.rs` & `app.rs` `SR-11` Execution Locks:**
  - **Pre-Start Confirmation State:** Shows current device state (`0c45:8006 · v1.82` or `0c45:7040 · BootROM`), verified target image (`v1.82 · Checksum 0x7855 · SHA-256 f1ab212d…`), exact backup path (`~/.local/state/c989m/fw-backups/<timestamp>/`), config restore mode, and warning banner (*"Do not unplug the keyboard during firmware programming (~10s)"*) — or a cyan `Demo Simulation — Zero Hardware I/O` banner in `Demo` mode — with **[Cancel]** and **[Confirm & Flash Firmware]**.
  - **Active Locked Progress State (`FirmwareFlashState::Running`, `SR-11`):**
    - `app.rs` blocks `ViewportCommand::Close` via `ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose)`, disables nav rail tabs, top-bar `Apply`/`Discard`, `Ctrl+Z`, and `Esc` dismissal.
    - Displays the 6-step milestone tracker (*1. Back up 5 tables → 2. Enter Mask-ROM ISP → 3. Verify `SN32F248B` (`0x0320`) & Erase 64 KiB → 4. Stream `1,024 × 64 B` pages → 5. Verify `0x7855` BootROM checksum → 6. Reboot `0c45:8006` & restore 5 tables*), live `page / 1,024` progress bar, and elapsed timer.
  - **BootROM Hold State (`FirmwareFlashState::HeldInBootRom`, `SR-10`):** Explains that `0x07` reboot was deliberately withheld after checksum mismatch / transfer interruption so the `SN32F248B` remains live in Mask-ROM ISP mode, offering one-click **[Retry Flash in BootROM]**.

---

## 4. Verification & Cross-Language Parity Test Plan

> **Mandatory Offline Open-Source CI Rule (Zero Vendor Firmware Blobs in Git):**
> Because `C989_FW_Upgrade_V1.82.exe` and `*.hex` vendor binaries are gitignored and never committed to the repository, **all required unit and integration tests in both Rust (`cargo test --workspace`) and Python (`python3 -m unittest`) MUST synthesize deterministic PE32 `.rsrc` + PKZIP + I32HEX fixtures in memory** so a fresh public `git clone` builds and passes `100%` offline with zero vendor files on disk. In addition, both test suites include an **auto-detected local hardware-vector test** that validates `C989_FW_Upgrade_V1.82.exe` (`0x7855` / SHA-256 `f1ab212d...`) whenever the file is present locally, skipping cleanly when absent.

| Layer | Test Method (Rust & Python Parity) | What It Proves |
| :--- | :--- | :--- |
| **Synthetic PE32 / ZIP / I32HEX (`0x00` vs `0xFF` Trap)** | In-memory fixture builder in `c989m-core/src/firmware.rs` & `tests/test_firmware.py` constructing a valid `PE32` (`MZ` → `PE\0\0` → `.rsrc` `RT_RCDATA/4012 == 0x00` + `RT_RCDATA/4011` DEFLATE PKZIP → UTF-16LE `Settings\UISettings.ini` + `Settings\FWFiles\SN32F240B_32.hex` with an unpopulated `0xE660..0xFFFB` gap and `:04FFFC005555AAAA03` footer) | Identical 64 KiB bytes, SHA-256, and `halfword_checksum16` across `.exe`, `.hex`, and `.bin`; proves `0x00` gap fill succeeds while `0xFF` fill yields a mismatched checksum trap; rejects corrupt ZIP CRC-32, encrypted `4012 != 0`, and HEX address overflows `> 0x10000` |
| **`SR-7` Structural & Authenticity Gate** | Mutation tests flipping each of the 6 `SR-7` checks independently (wrong byte length, unaligned/non-SRAM `Initial_SP`, even/out-of-range `Reset_Handler`, non-C989 `VID:PID`, missing `AA 42 89 5A FF 71 62 CC` magic, missing factory `aa 55` tails with `allow_custom_firmware = false` vs `true`, bad `CS1` footer) | Invalid or foreign firmware images abort purely in memory with exact structured diagnostics and **zero USB/ISP packets** |
| **ISP State Machine & `SR-8`–`SR-11` Gates** | Wire-level unit tests against `MockIspTransport` + `MockHidTransport` (Rust & Python) covering **Hot Runtime (`0c45:8006`)**, **Cold BootROM (`0c45:7040`)**, and **Injected Faults** | 1. `fsync` 5-table backup written to `fw-backups/<ts>/` *before* `AA 42 89 5A...` (`SR-9`);<br/>2. Wrong Chip ID (`!= 0x0320`) or `sec == 0xAA55` aborts *before* `0x05` erase (`SR-8.2`);<br/>3. Exact `0x01` → `0x03` (`CodeOption` preserved + `0x5A5A`) → `0x05` (`0x0400`) → `1,024 × 64 B` raw chunks → completion `GET_REPORT` halfword checksum → `0x07`;<br/>4. **Pre-`0x07` checksum mismatch withholds `0x07` (`SR-10`)** keeping MCU in BootROM and succeeding on retry;<br/>5. Post-reboot 5-table restore recovers customized keymaps, per-key RGB, and Smart Wheel byte-for-byte (while `--factory-defaults` preserves the disk backup and leaves factory defaults active) |
| **Auto-Detected Local `V1.82.exe` Vector Check** | Optional fixture check in `cargo test` & Python `unittest` triggered automatically when `C989_FW_Upgrade_V1.82.exe` exists in workspace root (or `$C989M_V182_EXE`); cleanly skipped on public CI clones | Verifies real vendor container end-to-end: `RT_RCDATA/4011` (`77,579 B`), `SN32F240B_32.hex` (`165,959 B`, CRC-32 `0x1AC14E3C`), `0x00`-filled 64 KiB SHA-256 `f1ab212de3f3bce2be603497ca47c53b86570f7f9e8122940cd10ee11f320c1d`, `halfword_checksum16 == 0x7855`, `Initial_SP == 0x20001658`, `Reset_Handler == 0x00005B41`, `bcd_version == 0x0182` (`1.82`) |
| **Runtime Protocol, Clean Matrix & Diagnostics Parity** | `c989m-core` & Python unit tests against `../../backups/*.bin`, `../../examples/profile.toml`, and synthetic sysfs trees (`8006` runtime, `7040` BootROM, missing `7040` udev rule, `HID-BPF` `0x65` vs `0xff`) | `04 05` Device Info version read (`1.82`), `04 18` stale-session retry, `04 02` mismatch abort before `04 f0`, 114-key clean `SlotInfo (slot, name, row, col, section, aliases)` & 12-group LED Tester parity (zero `VerificationStatus` / `--status` leftovers), Smart Wheel `0..5` parity, 0-diff TOML/JSON profile round-trips, transaction-spanning `HidLockGuard` + `C989M_LOCK_HELD=1` |
| **GUI `--licenses`, Headless Modals & 9-Shot Visual Audit** | `cargo test -p c989m-gui --locked` + `c989m-gui --licenses` + `c989m-gui --demo --screenshot-dir <dir>` Observer PNG inspection | `--licenses` prints embedded MIT + SIL OFL-1.1 + Bitstream Vera texts and exits `0`; all 6 tabs + 3 modals (`apply_modal`, `firmware_modal`, `setup_modal`) + `BootRomRecovery` banner + About license viewer render cleanly with zero panics, zero clipped text, and `SR-11` close/navigation locks enforced |
| **Post-Mortem Dependency & `unsafe` Surface Audit** | `cargo tree --workspace --edges normal,build --locked` + crate/license/FFI boundary review in **Gate F2** (`observer-fw-gui`) | Confirms `object` (`read_core`, `pe`), `zip` (`deflate`), `ihex`, and `sha2` introduce **zero** OpenSSL, **zero** new C/`-sys` libraries, and **zero** GTK/Qt/WebKit bloat; verifies permissive license compatibility across all direct & transitive crates; verifies `#![forbid(unsafe_code)]` holds across `c989m-core` and `c989m-gui`, with all FFI `unsafe` strictly confined to the documented host boundaries (`hidapi-hidraw`, `wayland-client`/`xkbcommon`/`glow` inside `eframe`) |
