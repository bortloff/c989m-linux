# Cloud Nine C989M (ErgoFS) — Linux Control & Protocol Reference

## Hardware & Environment
- **Device:** Cloud Nine C989M (SONiX OEM controller, USB `0c45:8006`, firmware `1.82.0.0`)
- **Host:** Linux (Wayland / X11; tested on Arch/CachyOS + Hyprland)
- **USB Interfaces:**
  - `if00`: 79-byte Boot/6KRO keyboard + 64-byte vendor Feature Report (Report ID `0x00`). All configuration I/O uses `if00`.
  - `if01`: 268-byte NKRO + Consumer Control + Mouse + Smart Wheel dial.

## Installed OS Integration
- **HID-BPF Descriptor Patch (`bpf/0010-CloudNine__C989M.bpf.c`):**
  - Stock `if00` descriptor sets `Logical Maximum = 0x00ff` (`26 ff 00` at offset `0x34`) but caps `Usage Maximum = 0x0065` (`2a 65 00` at offset `0x3b`), causing Linux `hid-input` to drop `F13`–`F24` (`0x68`–`0x73`).
  - BPF `hid_rdesc_fixup` patches byte `60` (`0x3c`) from `0x65` to `0xff`, gated by `probe()` checking `rdesc_size == 79 && rdesc[59..61] == 2a 65 00` so `if01` is untouched.
  - Managed via `udev-hid-bpf` (`/etc/udev-hid-bpf/`).
- **Non-Root Access (`udev/70-c989m.rules`):**
  - Numbered `< 73` so `73-seat-late.rules` applies the `uaccess` ACL.
  - Uses two rules (`ATTRS{idVendor/idProduct}` -> `ENV{C989M_HIDRAW}="1"`, then `ATTRS{bInterfaceNumber}=="00"` -> `TAG+="uaccess"`) because `idVendor` and `bInterfaceNumber` live on different sysfs parent devices.

## Wire Protocol (64-Byte HID Feature Reports on `if00`)
Linux `hidraw` `HIDIOCSFEATURE`/`HIDIOCGFEATURE` requires a leading `0x00` Report ID byte (65-byte buffer total).

### Session & Transaction State Machine
1. **Open session:** Send `04 18 00...` → read `04 18 00 01...`.
   - If the board replies `04 18 00 ff`, a previous session was left open and is now reset; send `04 18` once more to get `04 18 00 01`.
2. **Select table:** Send `04 <op> 00 00 00 00 00 00 <chunks> 00...`.
   - **Writes (odd opcodes):** Read ACK `04 <op> 00 01...`, then send `<chunks>` × 64-byte `SET_REPORT` packets.
   - **Reads (even opcodes):** No echo header; the first `GET_REPORT` immediately returns chunk `0`, followed by `<chunks> - 1` more `GET_REPORT`s.
3. **Verify / Close (`04 02`):** Send `04 02 00...` → read `04 02 00 01 <sum_lo> <sum_hi>...`.
   - `<sum>` is the 16-bit little-endian byte sum (`sum(payload) & 0xFFFF`) of all `<chunks> * 64` payload bytes.
   - For reads, `04 02` both verifies data integrity and cleanly closes the session.
   - For writes, **abort before commit if the checksum disagrees.**
4. **Commit writes (`04 f0`):** Send `04 f0 00...` → read `04 f0 00 01...`. Writes buffer to SPI flash.

### Safety Guardrails
- SONiX firmware performs **no write-bounds checking on SPI flash**. Never send a chunk count different from the verified table size.
- `04 f0` writes to SPI flash—safe for user-triggered updates and Hyprland mode hooks, **not** for high-FPS animations. (RAM-only live RGB `04 f5` exists on sibling SONiX boards, untested on `1.82.0.0`.)

## Verified Tables & Layouts

| Table | Read Op | Write Op | Chunks | Bytes | Tail |
| :--- | :---: | :---: | :---: | :---: | :---: |
| Top Layer Keymap | `0x10` | `0x11` | `10` | `640` | `aa 55` @ `638..639` |
| Lighting + Per-Key LEDs | `0x12` | `0x13` | `18` | `1152` | `aa 55` per 16B mode record |
| System Settings | `0x16` | `0x17` | `1` | `64` | `aa 55` @ `62..63` |
| Smart Wheel (4 modes) | `0x24` | `0x25` | `1` | `64` | `aa 55` @ `62..63` |
| Fn Layer Keymap | `0x26` | `0x27` | `10` | `640` | `aa 55` @ `638..639` |

### Keymaps (`0x10`/`0x11`, `0x26`/`0x27`)
- 159 × 4-byte slots (`payload[slot*4 : slot*4+4]`), 18-column row stride.
- **Confirmed Left-Column Slots (default example mapping: `F13`–`F20`):**
  - `M1=17` (`F13`), `M2=35` (`F14`), `M3=53` (`F15`), `M4=71` (`F16`)
  - `SELECT_ALL=90` (`F17`), `COPY=18` (`F18`), `PASTE=36` (`F19`), `CUT=54` (`F20`)
- **4-Byte Slot Encodings:**
  - `00 00 00 00` — Firmware default
  - `01 01 <mask> 00` — Mouse button (`01` L, `02` R, `04` Mid, `08` Back, `10` Fwd)
  - `02 <mod> <usage> 00` — Keyboard key (`mod`: standard HID modifier bitmask; `usage`: HID Page `0x07`, `F13`–`F24` = `0x68`–`0x73` confirmed working)
  - `03 <lo> <hi> 00` — Consumer Control (HID Page `0x0C`, 16-bit LE)
  - `05 02 <id> 00` — Windows host-app trigger (ErgoFS-only; Launch App & Text macros are not stored onboard)
  - `05 03 00 00` — Disabled / Blank

### Lighting (`0x12`/`0x13`)
- **Chunks 0–4 (bytes `0..319`):** 20 × 16-byte mode presets (`0x01`–`0x13` built-in effects, `0x80` User Define at index 19 / offset `304`).
  - Record layout: `[mode_id, R, G, B, 0, 0, 0, 0, rainbow(0/1), brightness(0..6), speed(0..9), 0, 0, 0, 0xaa, 0x55]`
- **Chunks 5–7 (bytes `320..511`):** Zero padding.
- **Chunks 8–16 (bytes `512..1087`):** 144 × 4-byte per-key LED slots (`80 R G B`). Same 18-column stride (**114 / 114 (100%)** mapped LED slots hardware-verified, including corrected slots `KP_7=50`, `KP_8=51`, `KP_9=52`, `BACKSLASH=67`, `ENTER=85`, `LEFT=99`, `DOWN=100`, `UP=101`, `RIGHT=102`).
- **Chunk 17 (bytes `1088..1151`):** Bytes `0..15` repeat the active mode's 16-byte record; rest zero.

### Smart Wheel (`0x24`/`0x25`)
- Bytes `0..15`: Four 4-byte entries `[func, R, G, B]` for dial slots 1–4.
- Verified clean checksum + `04 f0` commit from Linux (no extra `GET_REPORT` after chunk write).

| `func` | CLI / Profile Name | GUI Label | Hardware Behavior |
| :---: | :--- | :--- | :--- |
| `0` | `volume` | Volume | System volume up/down |
| `1` | `task` | Task Switcher | Alt+Tab task switcher |
| `2` | `scroll` | Vertical Scroll | Vertical mouse wheel scroll |
| `3` | `brightness` | Display Brightness | Display brightness up/down |
| `4` | `hscroll` | Horizontal Scroll | Horizontal scroll (`hscroll`) |
| `5` | `backlight` | Keyboard Backlight | Onboard keyboard LED brightness (`backlight`) |

## Native Desktop GUI (`c989m-gui`)
- Built in Rust (`rust/`) with `c989m-core` + `egui`/`eframe` (native Wayland & X11 OpenGL, zero GTK/Qt/WebKit dependencies, MIT-licensed).
- **Build & launch:**
  - Build release binary: `cd rust && cargo build --release -p c989m-gui` (outputs `rust/target/release/c989m-gui`).
  - Launch live: `./rust/target/release/c989m-gui` (auto-falls back to offline Demo Mode if no device is attached or permissions are missing, with a built-in Linux Setup Checklist modal).
  - Launch offline Demo Mode explicitly: `./rust/target/release/c989m-gui --demo`
- **Review & Apply / Direct Apply:** Edits stay staged in memory until you click **Apply**. By default this opens the **Review & Apply** diff modal; power users can optionally bypass the confirmation modal (*Skip this dialog next time* in the modal, or toggle *Confirm before flashing* in **System** — persisted in `${XDG_CONFIG_HOME:-~/.config}/c989m/gui.toml` as `skip_apply_confirm`). All 5 hardware safety gates remain active either way.
- **User & Arch/CachyOS installation:**
  - Non-root user install (symlinks `c989mctl` + `c989m-gui` into `~/.local/bin/` and writes `~/.local/share/applications/c989m.desktop` with an absolute `Exec=` path): `./packaging/install-user.sh --gui` (remove with `./packaging/install-user.sh --gui --uninstall`).
  - Arch/CachyOS package: `packaging/PKGBUILD-gui` (`cd packaging && makepkg -p PKGBUILD-gui -si`).
- **Architecture & Specification Docs (`docs/`):**
  - [REQUIREMENTS.md](docs/REQUIREMENTS.md) — Functional, safety, and non-functional requirements
  - [DESIGN.md](docs/DESIGN.md) — UI architecture, visual design system, and hardware canvas design
  - [IMPLEMENTATION.md](docs/IMPLEMENTATION.md) — Crate layout, wire protocol transport, worker model, and verification plan
  - [RUST_BLUEPRINT.md](docs/RUST_BLUEPRINT.md) — Rust engineering guardrails, lints, and RAII locking conventions
  - [TASKS.md](docs/TASKS.md) — Wave-based execution checklist and audit gates

## Tooling & Repository Overview
- Modular Python package in `./c989m/` with thin CLI wrapper `./c989mctl` (zero external dependencies; Python 3.11+ stdlib `tomllib`/`json`).
- Native Rust workspace in `./rust/` (`c989m-core` library + `c989m-gui` desktop configurator) with full TOML/JSON profile parity with `c989mctl`.
- Supported subcommands (non-root via `udev/70-c989m.rules`):
  - `status`, `rgb`, `perkey` (now accepts key names as well as slot numbers), `wheel`, `remap` (accepts full keymap names/aliases), `backup`.
  - `restore [DIR_OR_FILE]` (`c989m/restore.py`): strict pre-flight size, `aa 55` tail, lighting mode/padding/per-key prefix, and wheel bounds validation before any device I/O; skips unchanged tables by default, supports `--dry-run`, `--validate-only`, `--table`, `--force-all`, and read-back verification.
  - `keys` (`c989m/keymap.py`): offline physical matrix inspector (`--grid`, `--lookup`, `--kind`, `--status`) covering 114 mapped physical keys across the 18-column row stride (rows `0..6`, slots `0..125`), with **114 / 114 (100%)** per-key LED slots hardware-verified via `lighting_0x12.bin` + live 6-color LED probes (0 remaining inferred LED slots; including corrected slots `KP_7..KP_9 = 50..52`, `BACKSLASH = 67`, `ENTER = 85`, `LEFT = 99`, `DOWN = 100`, `UP = 101`, `RIGHT = 102`), plus 13 directly verified keymap anchors (`M1`–`M4`, `COPY`, `PASTE`, `CUT`, `SELECT_ALL`, `F1`–`F5`) and 101 keymap slots corroborated by the 100% verified LED matrix.
  - `profile {validate,diff,apply,export}` (`c989m/profile.py`, example in `examples/profile.toml`): declarative TOML & JSON profiles with diff-only flashing (skips unchanged tables to avoid SPI flash wear) and idempotent TOML/JSON export.
  - `probe {report,plan,light,restore}` (`c989m/probe.py`): flash-frugal 6-color batch LED hardware tester that saves original `0x12` lighting to `~/.cache/c989m/probe-restore-0x12.bin` before lighting a test batch and cleanly restores afterward.
- **Hyprland Lua Integration (`hypr/`):** drop-in `hypr/c989m.lua` + `flock`-serialized `hypr/c989m-hook.sh` tailored for Hyprland 0.57.2+ Lua (`hyprland-de` `custom.d/regular/*.lua` + `HLDE.apps`/`matugen.lua`), with `F13`–`F20` binds and a `c989m` submap.
- **Packaging (`pyproject.toml`, `packaging/PKGBUILD`, `packaging/PKGBUILD-gui`, `packaging/install-user.sh`):** PEP 621 stdlib-only Python package, Arch/CachyOS `PKGBUILD` (CLI) & `PKGBUILD-gui` (native GUI), and non-root `~/.local/bin/` user installer (with optional `--gui` desktop launcher install).
- Full baseline dumps saved in `./backups/*.bin`.
