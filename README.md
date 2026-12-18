# c989m-linux

Native Linux configurator, CLI, kernel HID-BPF patch, and Hyprland integration for the **Cloud Nine C989M (ErgoFS)** split ergonomic mechanical keyboard (`SONiX 0c45:8006`, firmware `1.82.0.0`).

`c989m-linux` replaces the Windows-only ErgoFS utility with a native Rust + `egui` desktop app (`c989m-gui`), a zero-dependency Python CLI (`c989mctl`), non-root `udev` + `HID-BPF` (`F13`–`F24`) Linux plumbing, and a drop-in Hyprland 0.57.2+ Lua module.

- **License:** [MIT](LICENSE) *(kernel BPF descriptor patch in `bpf/` is `GPL-2.0-only` as required by the Linux BPF verifier; bundled GUI fonts are Fira Sans under `OFL-1.1` and DejaVu Sans Mono under `Bitstream Vera / DejaVu`, see [`rust/assets/fonts/LICENSES.txt`](rust/assets/fonts/LICENSES.txt))*
- **Hardware:** Cloud Nine C989M (ErgoFS) — USB `0c45:8006`, interface `00` (79-byte Boot/Vendor Feature Report), firmware `1.82.0.0`

![Cloud Nine C989M Native Linux GUI — Lighting & Per-Key RGB Studio](docs/screenshots/lighting.png)

---

## Quick Start (Safe First Run)

1. **Install build dependencies** (requires **Rust 1.89+** / Edition 2024 — use [`rustup`](https://rustup.rs/) on Ubuntu/Debian where distro `rustc` is older; tiling WMs like Hyprland/Sway also need `xdg-desktop-portal` plus a backend such as `xdg-desktop-portal-gtk` or `xdg-desktop-portal-hyprland` for native Save/Open dialogs):
   ```bash
   # Arch / CachyOS
   sudo pacman -S --needed hidapi libxkbcommon wayland pkgconf libglvnd xdg-desktop-portal

   # Fedora
   sudo dnf install hidapi-devel libxkbcommon-devel wayland-devel pkg-config libglvnd-devel xdg-desktop-portal

   # Ubuntu / Debian
   sudo apt install libhidapi-dev libudev-dev libxkbcommon-dev libwayland-dev libegl-dev pkg-config xdg-desktop-portal
   ```
2. **Build `c989m-gui` and try it risk-free in Demo Mode** (no `udev` rule or keyboard required):
   ```bash
   cd rust && cargo build --release -p c989m-gui && cd ..
   ./rust/target/release/c989m-gui --demo
   ```
3. **Enable non-root USB access & back up your board first:**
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

- **Small native desktop binary (~8.2 MB stripped Rust):** Built with `egui`/`eframe` over native Wayland & X11 OpenGL and D-Bus `xdg-desktop-portal` file dialogs. Zero Electron, zero GTK, zero Qt, zero WebKit.
- **Zero background daemon:** Every keymap, lighting, per-key RGB, and Smart Wheel change is written directly to the keyboard's onboard SPI flash. Once applied, close the app and unplug/move the board anywhere.
- **Hardware-safe 5-gate flash pipeline:** SONiX firmware performs no SPI write-bounds checks. Every write from `c989m-core` and `c989mctl` passes five guardrails:
  1. **Strict 5-table structural validation** — verifies exact byte sizes, `0xaa 0x55` tail markers, all 20 lighting mode records, zero-padding regions, 144 `0x80` per-key LED prefixes, and Smart Wheel bounds (`0..5`) before touching USB.
  2. **Diff-only flashing** — compares staged tables against the live device snapshot and skips unchanged tables to minimize SPI flash wear.
  3. **Exact chunk sizing** — hard-coded chunk counts per opcode (`10` / `18` / `1` / `1` / `10` × 64-byte reports).
  4. **`04 02` 16-bit checksum verification before commit** — checks the board's returned 16-bit LE byte sum and aborts **before** sending `04 f0` on any mismatch or NACK.
  5. **Optional read-back verification + `flock` serialization** — verifies written bytes by reading the table back, and coordinates exclusive HID sessions across `c989m-gui`, `c989mctl`, and Hyprland hooks via `$XDG_RUNTIME_DIR/c989mctl.lock` (falling back to `/tmp/c989mctl-<uid>.lock` when `XDG_RUNTIME_DIR` is unset; overridable via `C989M_LOCK_FILE`).
- **100% file parity between GUI and CLI:** Declarative TOML/JSON profiles ([`examples/profile.toml`](examples/profile.toml)) and 5-file `.bin` flash backups (`top_0x10.bin` .. `fn_0x26.bin`) are completely interchangeable between `c989m-gui` and `c989mctl`.

---

## Native Desktop GUI (`c989m-gui`)

`c989m-gui` renders an interactive split-ergonomic C989M keyboard canvas above six focused views, with all edits staged in memory (`Ctrl+Z` undo, instant semantic diff, explicit **Apply**):

| View | What You Can Do |
| :--- | :--- |
| **Profiles** | Manage local profiles (`~/.config/c989m/profiles/`), import/export `c989mctl`-compatible `.toml`/`.json`, and inspect active key overrides, lighting, and Smart Wheel at a glance. |
| **Layout** | Edit **Top Layer** (`0x10`) and **Fn Layer** (`0x26`) with standard keys, `F13`–`F24`, modifier chords (`Ctrl`/`Shift`/`Alt`/`Super`/`RAlt`), mouse buttons, consumer media codes, disabled/blank, and factory defaults. Locked keys (`LFn`, `Backlight`, `RFn`) are clearly marked and selectable for status feedback. |
| **Lighting** | Configure all **20 onboard RGB effects** (`Static` through `Single-off` + `User define`), brightness (`0..6`), speed (`0..9`), and full-spectrum toggle. In `User define`, click or click-drag to paint per-key RGB, right-click to erase, `Alt+Click` or `Middle-Click` to sample a key's color, or fill zones (`All`, `WASD`, `QWERDF`, `0–9`, `Numpad`, `Macros`, `Arrows`, `Invert`, `Clear`). |
| **Smart Wheel** | Configure all 4 dial slots and ring LED colors across all 6 hardware-verified functions: **Volume**, **Task Switcher**, **Vertical Scroll**, **Display Brightness**, **Horizontal Scroll**, and **Keyboard Backlight**. |
| **LED Tester** | Built-in 6-color per-key RGB hardware tester for checking switches and LEDs by group. Automatically saves original `0x12` lighting to `~/.cache/c989m/probe-restore-0x12.bin` before lighting a batch, with one-click restore. |
| **System** | Switch between Live Hardware and Offline Demo Mode, create/restore validated 5-table `.bin` backups, reset Top/Fn layers into the staged buffer, inspect `settings_0x16.bin` (read-only), and toggle direct-apply mode. |

![Cloud Nine C989M Smart Wheel Configurator](docs/screenshots/wheel.png)

### Built-in Diagnostics, Demo Mode & Direct Apply
- **Linux Setup Checklist modal:** Click the top-bar status pill to inspect live read-only checks for USB enumeration (`0c45:8006`), non-root `/dev/hidraw*` permissions, and the `F13`–`F24` HID-BPF descriptor patch — complete with self-contained one-click copyable shell commands, **Re-check**, and one-click **Connect to Keyboard**. Never runs `sudo`.
- **Offline Demo Mode (`--demo`):** Launches against the bundled sample fixture tables in [`backups/`](backups/) *(an example board dump with `F13`–`F20` left-column remaps — **not** factory defaults; always back up your own keyboard first)* so you can explore the UI and author/export profiles safely without writing to hardware. Demo Mode clearly labels its apply button **Simulate Apply** and disables hardware backups until connected to Live Hardware.
- **Optional direct apply:** By default, **Apply** opens a **Review & Apply** modal showing exact per-table **Will flash** / **Unchanged** diffs and changed byte counts before flashing. Power users can check *"Skip this dialog next time"* (or toggle *"Confirm before flashing"* in **System**) to apply directly in one click — persisted in `~/.config/c989m/gui.toml` while keeping all 5 hardware safety gates active.

---

## Command-Line Interface (`c989mctl`)

`c989mctl` is a zero-dependency Python 3.11+ CLI (`c989m/`). Every destructive or multi-table command supports pre-flight validation and dry runs.

| Subcommand | Description |
| :--- | :--- |
| `status` | Read current lighting mode/color, all 4 Smart Wheel slots, Top-layer key overrides, and active Fn-layer bindings. |
| `backup [DIR]` | Dump all 5 onboard flash tables (`top_0x10.bin`, `lighting_0x12.bin`, `settings_0x16.bin`, `wheel_0x24.bin`, `fn_0x26.bin`). |
| `restore PATH` | Strictly validate and diff-only restore a backup directory or single `.bin` file (`--dry-run`, `--validate-only`, `--table`, `--force-all`). |
| `rgb` | Set global lighting mode (`static`, `breath`, `spectrum`, `user`, …), `-c RRGGBB`, `-b 0..6`, `-s 0..9`, `-r 0\|1`. |
| `perkey` | Edit the 144-slot per-key LED table (`--clear`, `--fill RRGGBB`, `--set KEY:RRGGBB`, `-b 0..6`). |
| `remap` | Read-modify-write a key slot on Top or Fn layer (`f13`, `ctrl+shift+x`, `mouse:back`, `consumer:0x0192`, `blank`, `default`). |
| `wheel` | Configure Smart Wheel slot `1..4` function (`volume`, `task`, `scroll`, `brightness`, `hscroll`, `backlight`) and ring color. |
| `keys` | Offline physical matrix & slot lookup (`--grid`, `--lookup NAME`, `--kind`, `--status`). |
| `profile` | Declarative TOML/JSON profile management: `validate`, `diff`, `apply`, and `export`. |
| `probe` | Flash-frugal 6-color per-key LED hardware tester: `report`, `plan`, `light`, and `restore`. |

### Quick CLI Examples

```bash
# Inspect current keyboard state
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
```

---

## Linux Setup & Installation

### 1. Non-Root USB Access (`udev`)

Install [`udev/70-c989m.rules`](udev/70-c989m.rules) so your logged-in desktop session gets `uaccess` read/write access to interface `00` (`/dev/hidraw*`) without `sudo`:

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

Requires **Rust `1.89+`** (Edition 2024 — install via [`rustup`](https://rustup.rs/) if your distro ships an older `rustc`), system `hidapi` (`hidapi-hidraw`), `libxkbcommon`, `wayland`, and OpenGL/EGL development headers (see [Quick Start](#quick-start-safe-first-run) for `pacman` / `dnf` / `apt` one-liners), plus `xdg-desktop-portal` + a desktop backend (`xdg-desktop-portal-gtk` or `xdg-desktop-portal-hyprland`) for native Save/Open dialogs on tiling window managers:

```bash
cd rust
cargo build --release -p c989m-gui

# Launch against your connected keyboard (falls back to Demo Mode if unplugged)
./target/release/c989m-gui

# Or launch explicitly in offline Demo Mode
./target/release/c989m-gui --demo
```

### 4. User Install (`~/.local/bin`, No `sudo`)

[`packaging/install-user.sh`](packaging/install-user.sh) creates symlinks in `~/.local/bin` (and optionally installs the desktop launcher into `~/.local/share/applications/c989m.desktop`) and runs read-only `udev` / `HID-BPF` diagnostics:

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

## Safety & Known Limitations

![Cloud Nine C989M Review & Apply Diff Modal](docs/screenshots/apply_modal.png)

- **SPI flash endurance:** On firmware `1.82.0.0`, `04 f0` commits changes to onboard SPI flash. Manual edits, profile applies, and explicit Hyprland submap transitions are low-frequency and safe, and diff-only flashing skips unchanged tables. Do **not** drive high-FPS lighting animations or per-window-focus loops through `c989mctl`. *(A RAM-only live RGB opcode `04 f5` exists on sibling SONiX boards, but is untested on `1.82.0.0` and intentionally not exposed.)*
- **`settings_0x16.bin` is read-only in v1:** The 64-byte system settings table is backed up, validated, and inspectable in hex, but writing unverified firmware flags (such as Fn momentary vs. toggle) is intentionally disabled in `c989m-gui` until confirmed on hardware.
- **No host-intercepted macro daemon:** On Windows, ErgoFS "Launch App" and "Text" macros use `05 02 <id> 00` host triggers handled by a resident Windows utility rather than onboard storage. On Linux, bind `F13`–`F24` directly in Hyprland, Sway, GNOME, or KDE — or build a companion tool on top of the MIT-licensed `c989m-core` crate.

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
