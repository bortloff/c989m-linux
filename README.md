# c989m-linux

Native Linux configurator, CLI, SONiX `SN32F248B` firmware updater, kernel HID-BPF patch, and Hyprland integration for the **Cloud Nine C989M (ErgoFS)** split ergonomic mechanical keyboard (`SONiX 0c45:8006`, firmware `1.82.0.0`, Mask-ROM recovery `0c45:7040`).

`c989m-linux` replaces the Windows-only ErgoFS utility and firmware upgrader with a native Rust + `egui` desktop app (`c989m-gui`), a zero-dependency Python 3.11+ CLI (`c989mctl`), non-root dual-PID `udev` + `HID-BPF` (`F13`–`F24`) Linux plumbing, and a drop-in Hyprland 0.57.2+ Lua module.

- **License:** [MIT](LICENSE) *(kernel BPF descriptor patch in `bpf/` is `GPL-2.0-only` as required by the Linux BPF verifier; bundled GUI fonts are Fira Sans under `OFL-1.1` and DejaVu Sans Mono under `Bitstream Vera / DejaVu`, see [`rust/assets/fonts/LICENSES.txt`](rust/assets/fonts/LICENSES.txt) or run `c989m-gui --licenses`)*
- **Hardware:** Cloud Nine C989M (ErgoFS) — SONiX `SN32F248B`, runtime USB `0c45:8006` + Mask-ROM BootROM ISP recovery `0c45:7040` on interface `00`, firmware `1.82.0.0`

> **Single-Unit Hardware Notice (*Works On My Machine / YMMV*):** Every runtime opcode (`04 05`, `04 10`–`04 27`, `04 02`, `04 f0`), 114-key matrix & per-key LED coordinate, `0x00`-filled `64 KiB` NOR flash layout, and `SN32F248B` (`0x00000320`) Mask-ROM ISP recovery flow in this project was reverse-engineered and hardware-verified on a **single retail Cloud Nine C989M unit** (`0c45:8006`, firmware `1.82.0.0`, cold-boot Mask-ROM `0c45:7040`). Other production batches, PCB revisions, or the sibling `0c45:8009` PID have not been tested by the author — always run `./c989mctl backup` and `--dry-run` before flashing.

![Cloud Nine C989M Native Linux GUI — Lighting & Per-Key RGB Studio](docs/screenshots/lighting.png)

---

## Quick Start (Safe First Run)

1. **Install build dependencies** (requires **Rust 1.89+** / Edition 2024 — use [`rustup`](https://rustup.rs/) on Ubuntu/Debian where distro `rustc` is older; tiling WMs like Hyprland/Sway also need `xdg-desktop-portal` plus a backend such as `xdg-desktop-portal-gtk` or `xdg-desktop-portal-hyprland` for native Save/Open dialogs):
   ```bash
   # Arch / CachyOS
   sudo pacman -S --needed systemd-libs libxkbcommon wayland pkgconf libglvnd lld xdg-desktop-portal

   # Fedora
   sudo dnf install systemd-devel libxkbcommon-devel wayland-devel pkg-config libglvnd-devel lld xdg-desktop-portal

   # Ubuntu / Debian
   sudo apt install libudev-dev libxkbcommon-dev libwayland-dev libegl-dev pkg-config lld xdg-desktop-portal
   ```
2. **Build `c989m-gui` (or grab the prebuilt `c989m-gui-v*-linux-x86_64.tar.gz` archive from [GitHub Releases](https://github.com/bortloff/c989m-linux/releases)) and try it risk-free in Demo Mode** (no `udev` rule or keyboard required):
   ```bash
   cd rust && cargo build --release --locked -p c989m-gui && cd ..
   ./rust/target/release/c989m-gui --demo
   ```
3. **Enable non-root USB access (`0c45:8006` runtime + `0c45:7040` BootROM recovery) & back up your board first:**
   ```bash
   sudo install -Dm644 udev/70-c989m.rules /etc/udev/rules.d/70-c989m.rules
   sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw

   # Save a clean 5-table backup of your actual keyboard before making any changes
   ./c989mctl backup ~/.config/c989m/backup-factory

   # Launch against live hardware (or install into ~/.local/bin + desktop menu)
   ./packaging/install-user.sh --gui
   ./rust/target/release/c989m-gui
   ```

---

## Why This Exists & Design Philosophy

- **Lean Wayland-native desktop binary (~5.4 MiB stripped Rust):** Built with `egui`/`eframe` over native Wayland OpenGL (with optional `--features x11` support), D-Bus `xdg-desktop-portal` file dialogs, Unicode-subsetted English/UI fonts ([`rust/assets/fonts/subset-fonts.sh`](rust/assets/fonts/subset-fonts.sh)), Fat LTO + `panic = "abort"`, multi-threaded LLVM `lld` linking, and self-contained MIT & font license output (`c989m-gui --licenses`). Zero Electron, zero GTK, zero Qt, zero WebKit, zero OpenSSL.
- **Zero background daemon:** Every keymap, lighting, per-key RGB, and Smart Wheel change is written directly to the keyboard's onboard SPI/NOR flash. Once applied, close the app and unplug/move the board anywhere.
- **Hardware-safe 5-gate config flash pipeline (`SR-1`–`SR-5`):** SONiX firmware performs no flash write-bounds checks. Every table write from `c989m-core` and `c989mctl` passes five guardrails:
  1. **Strict 5-table structural validation** — verifies exact byte sizes, `0xaa 0x55` tail markers, all 20 lighting mode records, zero-padding regions, 144 `0x80` per-key LED prefixes, and Smart Wheel bounds (`0..5`) before touching USB.
  2. **Diff-only flashing** — compares staged tables against the live device snapshot and skips unchanged tables to minimize flash wear.
  3. **Exact chunk sizing** — hard-coded chunk counts per opcode (`10` / `18` / `1` / `1` / `10` × 64-byte reports).
  4. **`04 02` 16-bit checksum verification before commit** — checks the board's returned 16-bit LE byte sum and aborts **before** sending `04 f0` on any mismatch or NACK.
  5. **Optional read-back verification + `flock` serialization** — verifies written bytes by reading the table back, and coordinates exclusive HID sessions across `c989m-gui`, `c989mctl`, and Hyprland hooks via `$XDG_RUNTIME_DIR/c989mctl.lock` (falling back to `/tmp/c989mctl-<uid>.lock` when `XDG_RUNTIME_DIR` is unset; overridable via `C989M_LOCK_FILE`).
- **Native SONiX `SN32F248B` firmware updater & `0c45:7040` BootROM recovery (`SR-7`–`SR-11`):** Both `c989m-gui` and `c989mctl` ingest the unmodified Windows `C989_FW_Upgrade_V1.82.exe` archive (PE32 `.rsrc` PKZIP → UTF-16LE `UISettings.ini` → `0x00`-filled `64 KiB` `I32HEX`), standalone `.hex`, or raw `64 KiB` `.bin` **100% in memory** without Wine or external tools. Pre-flight `SR-7` verifies ARMv6-M vectors, C989M USB descriptors, OEM Enter-ISP magic, factory table tails, and the `CS1` `55 55 AA AA` footer; `SR-8` verifies Chip ID `0x00000320` and unlocked security before erase; `SR-9` `fsync`s all 5 live config tables to `~/.local/state/c989m/fw-backups/<timestamp>/` before entering ISP; `SR-10` withholds the `0x07` reboot command on any post-program checksum mismatch so the MCU stays safely recoverable in Mask-ROM (`0c45:7040`); and `SR-11` holds `c989mctl.lock` (plus `SIGINT`/`SIGTERM` deferral / GUI close lock) across backup → ISP flash → reboot → 5-table restore.
- **100% file parity & standalone independence:** `c989m-gui` (pure Rust) and `c989mctl` (pure Python 3.11+ stdlib) never shell out to each other, yet share identical declarative TOML/JSON profiles ([`examples/profile.toml`](examples/profile.toml)), 5-file `.bin` flash backups (`top_0x10.bin` .. `fn_0x26.bin`), and firmware SHA-256 / `0x7855` halfword checksums.

---

## Native Desktop GUI (`c989m-gui`)

`c989m-gui` renders an interactive split-ergonomic C989M keyboard canvas above six focused views, with all edits staged in memory (`Ctrl+Z` undo, instant semantic diff, explicit **Apply**):

| View | What You Can Do |
| :--- | :--- |
| **Profiles** | Manage local profiles (`~/.config/c989m/profiles/`), import/export `c989mctl`-compatible `.toml`/`.json`, and inspect active key overrides, lighting, and Smart Wheel at a glance. |
| **Layout** | Edit **Top Layer** (`0x10`) and **Fn Layer** (`0x26`) with standard keys, `F13`–`F24`, modifier chords (`Ctrl`/`Shift`/`Alt`/`Super`/`RAlt`), mouse buttons, consumer media codes, disabled/blank, and factory defaults. Locked keys (`LFn`, `Backlight`, `RFn`) are clearly marked and selectable for status feedback. |
| **Lighting** | Configure all **20 onboard RGB effects** (`Static` through `Single-off` + `User define`), brightness (`0..6`), speed (`0..9`), and full-spectrum toggle. In `User define`, click or click-drag to paint per-key RGB, right-click to erase, `Alt+Click` or `Middle-Click` to sample a key's color, or fill zones (`All`, `WASD`, `QWERDF`, `0–9`, `Numpad`, `Macros`, `Arrows`, `Invert`, `Clear`). |
| **Smart Wheel** | Configure all 4 dial slots and ring LED colors across all 6 hardware-verified functions: **Volume**, **Task Switcher**, **Vertical Scroll**, **Display Brightness**, **Horizontal Scroll**, and **Keyboard Backlight**. |
| **LED Tester** | Clean 12-group (`Numpad`, `Macros`, `Nav`, `Bottom`, `Row 0`..`Row 6`, `All`) 6-color per-key RGB hardware tester for checking switches and LEDs in 6-key batches. Automatically saves original `0x12` lighting to `~/.cache/c989m/probe-restore-0x12.bin` before lighting a batch, with one-click restore. |
| **System** | Inspect live `04 05` + USB `bcdDevice` firmware identity (`v1.82 · SN32F248B`), run **Firmware Update & Recovery** (`.exe` / `.hex` / `.bin` `SR-7` verification, 5-table preservation, and cold-boot `0c45:7040` Mask-ROM recovery), view embedded MIT & font licenses, switch between Live Hardware and Offline Demo Mode, create/restore 5-table `.bin` backups, inspect `settings_0x16.bin` (read-only), and toggle direct-apply mode. |

![Cloud Nine C989M Smart Wheel Configurator](docs/screenshots/wheel.png)

### Built-in Diagnostics, BootROM Recovery, Demo Mode & Direct Apply
- **Linux Setup Checklist modal:** Click the top-bar status pill to inspect live read-only checks for dual-PID USB enumeration (`0c45:8006` runtime + `0c45:7040` Mask-ROM recovery), non-root `/dev/hidraw*` permissions (including flagging older `v1.0` `8006`-only `udev` rules that lack `0c45:7040`), and the `F13`–`F24` HID-BPF descriptor patch — complete with copyable shell commands, **Re-check**, and one-click **Connect to Keyboard**. Never runs `sudo`.
- **`0c45:7040` Mask-ROM BootROM recovery:** If a keyboard enumerates in cold-boot SONiX Mask-ROM ISP mode (`0c45:7040`, e.g. after a power loss mid-flash), `c989m-gui` automatically enters **BootROM Recovery Mode**, switches to **System → Firmware Update & Recovery**, pre-populates the latest timestamped backup from `~/.local/state/c989m/fw-backups/`, and lets you re-flash firmware and restore your 5 config tables in one guided flow.
- **Non-skippable Firmware Flash Confirmation modal:** Even when *"Confirm before flashing"* is unchecked for routine keymap/RGB edits, firmware programming always presents an explicit confirmation modal with `SR-7` verification metadata (`0x7855` halfword checksum, SHA-256), backup destination, and a locked 1,024-page progress checklist (`SR-11`).
- **Offline Demo Mode (`--demo`):** Launches against the bundled sample fixture tables in [`backups/`](backups/) *(an example board dump with `F13`–`F20` left-column remaps — **not** factory defaults; always back up your own keyboard first)* so you can explore the UI, test profile authoring, and simulate the 1,024-page firmware update pipeline (`MockIspTransport`) with zero hardware I/O.
- **Optional direct apply (routine config tables only):** By default, **Apply** opens a **Review & Apply** modal showing exact per-table **Will flash** / **Unchanged** diffs and changed byte counts before flashing. Power users can check *"Skip this dialog next time"* (or toggle *"Confirm before flashing"* in **System**) — persisted in `~/.config/c989m/gui.toml` while keeping all 5 hardware safety gates active.

![Cloud Nine C989M Firmware Flash Confirmation Modal](docs/screenshots/firmware_modal.png)

---

## Command-Line Interface (`c989mctl`)

`c989mctl` is a zero-dependency Python 3.11+ CLI (`c989m/`). Every destructive or multi-table command supports pre-flight validation and dry runs.

| Subcommand | Description |
| :--- | :--- |
| `status` | Read live firmware version (`04 05` + `bcdDevice`, or `0c45:7040` BootROM recovery status), lighting mode/color, all 4 Smart Wheel slots, Top-layer overrides, and active Fn-layer bindings. |
| `backup [DIR]` | Dump all 5 onboard flash tables (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`). |
| `restore PATH` | Strictly validate and diff-only restore a backup directory or single `.bin` file (`--dry-run`, `--validate-only`, `--table`, `--force-all`). |
| `rgb` | Set global lighting mode (`static`, `breath`, `spectrum`, `user`, …), `-c RRGGBB`, `-b 0..6`, `-s 0..9`, `-r 0\|1`. |
| `perkey` | Edit the 144-slot per-key LED table (`--clear`, `--fill RRGGBB`, `--set KEY:RRGGBB`, `-b 0..6`). |
| `remap` | Read-modify-write a key slot on Top or Fn layer (`f13`, `ctrl+shift+x`, `mouse:back`, `consumer:0x0192`, `blank`, `default`). |
| `wheel` | Configure Smart Wheel slot `1..4` function (`volume`, `task`, `scroll`, `brightness`, `hscroll`, `backlight`) and ring color. |
| `keys` | Offline 159-slot keymap & 144-slot per-key LED matrix lookup (`--grid`, `--lookup SPEC`, `--kind {keymap,led,both}`). |
| `profile` | Declarative TOML/JSON profile management: `validate`, `diff`, `apply`, and `export`. |
| `probe` | Flash-frugal 12-group 6-color per-key LED hardware tester: `report`, `plan`, `light`, and `restore` (`--group {numpad,macros,nav,bottom,row0..row6,all}` or `--slots`). |
| `firmware` | SONiX `SN32F248B` firmware suite: `version [--json]`, offline `inspect <FILE> [--allow-custom-firmware] [--json]`, and `update <FILE> [--dry-run] [--factory-defaults] [--restore-from DIR] [--allow-custom-firmware] [--yes]`. |

### Quick CLI Examples

```bash
# Inspect current keyboard state (including live 04 05 firmware version)
./c989mctl status

# Take a full 5-table backup before experimenting
./c989mctl backup ~/.config/c989m/backup

# Validate, diff, and apply a declarative profile (diff-only: skips unchanged tables)
./c989mctl profile validate examples/profile.toml
./c989mctl profile diff examples/profile.toml
./c989mctl profile apply examples/profile.toml

# Export current onboard state to a portable TOML profile
./c989mctl profile export -o ~/.config/c989m/my-layout.toml

# Map left-column M1 to F13 and configure Smart Wheel slot 4 to Keyboard Backlight
./c989mctl remap M1 f13
./c989mctl wheel 4 -f backlight -c 22d3ee

# Set static cyan backlight at brightness 5, or light WASD in per-key User mode
./c989mctl rgb -m static -c 22d3ee -b 5
./c989mctl perkey --clear --set W:ffffff --set A:ffffff --set S:ffffff --set D:ffffff -b 5

# Inspect the physical 18-column matrix or preview a 6-color LED Hardware Tester batch offline
./c989mctl keys --grid --kind both
./c989mctl probe plan --group numpad
```

### Firmware Inspection, Update & `0c45:7040` BootROM Recovery (`c989mctl firmware`)

```bash
# Read live firmware version via 04 05 Device Info + USB bcdDevice (strictly read-only)
./c989mctl firmware version
./c989mctl firmware version --json

# Offline SR-7 inspection of the official Windows updater .exe, .hex, or 64 KiB .bin (zero USB I/O)
./c989mctl firmware inspect C989_FW_Upgrade_V1.82.exe
./c989mctl firmware inspect C989_FW_Upgrade_V1.82.exe --json

# Dry-run pre-flight against live hardware (validates image + live 5 tables, zero writes / zero ISP packets)
./c989mctl firmware update C989_FW_Upgrade_V1.82.exe --dry-run

# Update firmware while automatically backing up & restoring all 5 config tables
# (pass --factory-defaults to skip post-flash restore, --allow-custom-firmware for custom builds, --yes for scripts)
./c989mctl firmware update C989_FW_Upgrade_V1.82.exe

# Cold-boot 0c45:7040 SONiX Mask-ROM ISP recovery (optionally restoring a saved 5-table backup folder)
./c989mctl firmware update C989_FW_Upgrade_V1.82.exe --restore-from ~/.config/c989m/backup-factory
```

---

## Linux Setup & Installation

### 1. Non-Root Dual-PID USB Access (`udev`)

Install [`udev/70-c989m.rules`](udev/70-c989m.rules) so your logged-in desktop session gets `uaccess` read/write access on interface `00` (`/dev/hidraw*`) for **both** normal runtime operation (`0c45:8006`) and cold-boot SONiX `SN32F248B` Mask-ROM ISP recovery (`0c45:7040`) without `sudo` *(users upgrading from `v1.0` should reinstall this rule so `0c45:7040` recovery is covered)*:

```bash
sudo install -Dm644 udev/70-c989m.rules /etc/udev/rules.d/70-c989m.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=hidraw
```

### 2. Unlocking `F13`–`F24` via `udev-hid-bpf` (Optional, Recommended)

The C989M's stock `if00` HID report descriptor caps `Usage Maximum` at `0x65`, causing Linux `hid-input` to drop `F13`–`F24` (`0x68`–`0x73`) even when flashed to onboard keymaps. [`bpf/0010-CloudNine__C989M.bpf.c`](bpf/0010-CloudNine__C989M.bpf.c) patches byte `60` from `0x65` to `0xff` on `if00` only (leaving `if01` untouched).

Requires `clang`, `libbpf` headers, `bpftool` (to generate `vmlinux.h` from your running kernel's BTF), and `udev-hid-bpf`:

```bash
# Generate vmlinux.h from your running kernel BTF into /tmp
bpftool btf dump file /sys/kernel/btf/vmlinux format c > /tmp/vmlinux.h

# Compile and install via udev-hid-bpf
clang -O2 -g -target bpf -I /tmp -I bpf -c bpf/0010-CloudNine__C989M.bpf.c -o /tmp/0010-CloudNine__C989M.bpf.o
sudo udev-hid-bpf install /tmp/0010-CloudNine__C989M.bpf.o
```

Replug the keyboard (or trigger `udev`) and confirm in `c989m-gui`'s **Setup Checklist** modal that the HID-BPF check turns green.

> **XKB `F13`–`F20` heads-up (GNOME / KDE / Sway / X11):** Standard Linux XKB (`symbols/inet`) remaps `KEY_F13`–`KEY_F20` to multimedia keysyms (`XF86Tools`, `XF86Launch5`–`9`, `F19`, and **`XF86AudioMicMute` on `F20`**). If you map `CUT` to `F20`, pressing it on GNOME, KDE, or Sway will toggle your microphone mute until you rebind `XF86AudioMicMute` (or bind raw evdev/XKB keycodes `code:191`–`code:198` as shown in [`hypr/README.md`](hypr/README.md)).

### 3. Build & Run `c989m-gui`

Requires **Rust `1.89+`** (Edition 2024 — install via [`rustup`](https://rustup.rs/) if your distro ships an older `rustc`), `libudev` (`systemd-libs` / `libudev-dev` / `systemd-devel`), `libxkbcommon`, `wayland`, and OpenGL/EGL development headers (see [Quick Start](#quick-start-safe-first-run) for `pacman` / `dnf` / `apt` one-liners), plus `xdg-desktop-portal` + a desktop backend (`xdg-desktop-portal-gtk` or `xdg-desktop-portal-hyprland`) for native Save/Open dialogs on tiling window managers:

```bash
cd rust
cargo build --release --locked -p c989m-gui

# Optional Cargo features (fused off by default to keep the binary lean):
#   --features x11                Enable legacy X11/GLX windowing alongside Wayland
#   --features screenshot-driver  Enable deterministic `--screenshot-dir <dir>` PNG capture harness

# Launch against your connected keyboard (or 0c45:7040 BootROM recovery; falls back to Demo Mode if unplugged)
./target/release/c989m-gui

# Or launch explicitly in offline Demo Mode
./target/release/c989m-gui --demo

# Print embedded MIT and bundled font licenses (OFL-1.1 + Bitstream Vera / DejaVu) without opening a window
./target/release/c989m-gui --licenses
```

### 4. User Install (`~/.local/bin`, No `sudo`)

[`packaging/install-user.sh`](packaging/install-user.sh) creates symlinks in `~/.local/bin` (and optionally installs the desktop launcher into `~/.local/share/applications/c989m.desktop`) and runs read-only `udev` (including `0c45:7040` BootROM rule coverage) and `HID-BPF` diagnostics:

```bash
# CLI only
./packaging/install-user.sh

# CLI + c989m-gui binary + desktop menu entry (build the release binary first)
./packaging/install-user.sh --gui

# Uninstall symlinks
./packaging/install-user.sh --gui --uninstall
```

### 5. Arch / CachyOS Packages (`PKGBUILD`)

Build and install system packages directly from a local checkout:

```bash
# CLI + udev rules + BPF source + docs
cd packaging && makepkg -si

# Native Rust desktop GUI + desktop entry
cd packaging && makepkg -p PKGBUILD-gui -si
```

---

## Hyprland Integration

A drop-in Hyprland 0.57.2+ Lua module lives in [`hypr/c989m.lua`](hypr/c989m.lua) (see [`hypr/README.md`](hypr/README.md) for full setup and customization):

- **Left-column `F13`–`F20` binds via XKB keycodes (`code:191`–`code:198`):** Bypasses `symbols/inet` remapping cleanly across keyboard layouts (scratchpad, clipboard picker, screenshot, `c989m` submap, launcher, color picker, float/pin, lock/close).
- **`c989m` submap (`M4` / `F16`):** Repeating arrow/Vim window resizing (`40px` / `Shift` `10px`), floating/center controls, brightness presets (`0`–`4`), profile apply (`p`), and optional submap RGB sync serialized through `flock` ([`hypr/c989m-hook.sh`](hypr/c989m-hook.sh)).
- **Auto-floating `c989m-gui` window rule:** Enabled by default (`float_gui = true`, `gui_size = { 1280, 800 }`) so `c989m-gui` opens centered at its intended ergonomic proportions rather than being squished by tiling.

---

## Safety, Scope & Intentional Non-Goals

![Cloud Nine C989M Review & Apply Diff Modal](docs/screenshots/apply_modal.png)

`c989m-linux` is feature-complete at `v1.2.0` and intentionally scoped. Beyond hardware flash safety, the boundaries below reflect deliberate engineering decisions rather than unfinished work (everything is MIT-licensed if downstream forks want to explore them):

- **Internal NOR flash endurance (`04 f0`):** On firmware `1.82.0.0`, `04 f0` erases and programs internal MCU NOR flash pages (`0x9080..0xA6BF`). Manual edits, profile applies, and explicit Hyprland submap transitions are low-frequency and safe, and diff-only flashing skips unchanged tables. Do **not** drive high-FPS lighting animations or per-window-focus loops through `c989mctl`. *(A RAM-only live RGB opcode `04 f5` exists on sibling SONiX boards, but is untested on `1.82.0.0` and intentionally not exposed.)*
- **`settings_0x16.bin` (`0x16`/`0x17`) is intentionally read-only:** The 64-byte system settings table is backed up, structurally validated, preserved across firmware updates, and inspectable in hex, but mutating unverified firmware flags (such as `Fn` momentary vs. toggle) is deliberately excluded rather than risking undocumented NOR flash state.
- **Onboard hardware macro table (`0x14`/`0x15`, `3,136 B` at `0x97C0..0xA3FF`) is intentionally unexposed:** Raw onboard keystroke sequence storage is skipped in both `c989mctl` and `c989m-gui` — mapping left-column keys to `F13`–`F24` and binding actions in your Wayland compositor or desktop environment is more flexible and avoids repeated flash writes.
- **No resident host-macro daemon (`05 02 <id> 00` triggers):** On Windows, ErgoFS "Launch App" and "Text" macros rely on a background tray process intercepting vendor `05 02` reports rather than onboard storage. `c989m-linux` ships zero background daemons; bind `F13`–`F24` natively in Hyprland, Sway, GNOME, or KDE, or build a companion daemon on top of `c989m-core`.
- **No custom firmware modification tools, vendor binary redistribution, or cloud auto-updater:** Firmware tooling strictly inspects, validates (`SR-7`–`SR-11`), and flashes user-supplied images (`.exe`, `.hex`, `.bin`). Custom firmware patching/modification tools, proprietary vendor firmware blobs, and background internet update checks are intentionally excluded.
- **Opinionated Linux, Wayland-first & English/ASCII defaults:** Built specifically for Linux (`hidraw`, `udev`, `HID-BPF`; Windows and macOS ports/code-signing are out of scope). `c989m-gui` defaults to pure Wayland (`--features x11` is opt-in at compile time) and bundles English + UI-symbol subsetted fonts to keep the binary lean ([`rust/assets/fonts/subset-fonts.sh`](rust/assets/fonts/subset-fonts.sh) is included for downstream i18n rebuilds).
- **Standalone CLI and GUI separation (no merged binary or extra desktop chrome):** `c989mctl` (zero-dependency Python 3.11+ stdlib for headless scripting) and `c989m-gui` (native Rust + `egui` desktop app) are kept completely independent by design, coordinating only via `flock` on `c989mctl.lock`. Shell tab-completion generators and custom icon themes are likewise omitted in favor of concise `--help` output and standard freedesktop `Icon=input-keyboard`.

---

## Documentation & Architecture

- [`PROTOCOL.md`](PROTOCOL.md) — SONiX `0c45:8006` wire protocol, 64-byte feature report state machine, table layouts, and verified key/LED/wheel encodings
- [`hypr/README.md`](hypr/README.md) — Hyprland 0.57.2+ Lua module, `code:191`–`code:198` keybinds, `c989m` submap, and window rules
- [`examples/profile.toml`](examples/profile.toml) — Annotated declarative profile example
- [`docs/REQUIREMENTS.md`](docs/REQUIREMENTS.md) — Functional, safety, and non-functional requirements
- [`docs/DESIGN.md`](docs/DESIGN.md) — Architecture, visual design system, and ergonomic canvas geometry
- [`docs/IMPLEMENTATION.md`](docs/IMPLEMENTATION.md) — Crate layout, wire transport, worker model, and parity test plan
- [`docs/RUST_BLUEPRINT.md`](docs/RUST_BLUEPRINT.md) — Rust engineering guardrails, lints, and RAII locking conventions
- [`docs/TASKS.md`](docs/TASKS.md) — Wave-based implementation plan and audit gates
- [`LICENSE`](LICENSE) — MIT License
