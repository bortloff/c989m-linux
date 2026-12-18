# Cloud Nine C989M — Hyprland Lua Integration

Drop-in Hyprland 0.57.2+ Lua module for the Cloud Nine C989M (ErgoFS), designed for `vaxby`'s `hyprland-de` layout and verified against `/usr/share/hypr/stubs/hl.meta.lua`.

> **Note:** Nothing in `~/.config/hypr` is modified automatically. Activate this integration explicitly using one of the commands below whenever you are ready.

## How It Fits Into `hyprland-de`

`~/.config/hypr/hyprland.lua` loads configuration in four stages:

1. `require("./conf.d/init/*.lua")` — sets `HLDE.apps` (`defaultApps.lua`) and live matugen colors (`matugen.lua`, exposed via `HLDE.raw_color(...)`).
2. `require_optional("./custom.d/init/*.lua")` — your early custom overrides.
3. `require("./conf.d/regular/*.lua")` — default binds, rules, settings, autostart.
4. `require_optional("./custom.d/regular/*.lua")` — **wildcard auto-loader for user Lua modules.**

Dropping `c989m.lua` into `~/.config/hypr/custom.d/regular/` lets it inherit `HLDE.apps.*` and live matugen palette colors (`primary` and `error`) automatically without editing any managed `conf.d/` files. It also degrades gracefully with sensible defaults if `HLDE` is absent on a standalone Hyprland Lua config.

## Activation

**Recommended (symlink — stays up to date with the repo and auto-locates `c989m-hook.sh` & `c989mctl`):**

```bash
ln -s /home/sharivegas/dev/c989m-linux/hypr/c989m.lua \
      ~/.config/hypr/custom.d/regular/c989m.lua
```

**Optional CLI symlinks in `~/.local/bin`:**

```bash
mkdir -p ~/.local/bin
ln -s /home/sharivegas/dev/c989m-linux/c989mctl ~/.local/bin/c989mctl
ln -s /home/sharivegas/dev/c989m-linux/hypr/c989m-hook.sh ~/.local/bin/c989m-hook.sh
```

**Alternative (standalone copy to tweak locally):**

```bash
cp /home/sharivegas/dev/c989m-linux/hypr/c989m.lua \
   ~/.config/hypr/custom.d/regular/c989m.lua
```

Reload Hyprland (`hyprctl reload`) after linking or copying.

## Left-Column Keybinds (`F13`–`F20` via `code:191`–`code:198`)

Matches the onboard Top-layer (`0x10`) layout documented in [PROTOCOL.md](../PROTOCOL.md) (requires the HID-BPF descriptor fixup in `bpf/0010-CloudNine__C989M.bpf.c` so Linux `hid-input` emits `KEY_F13`–`KEY_F20`).

> **Why `code:191`–`code:198` instead of `"F13"`–`"F20"`?**  
> Standard Linux XKB (`symbols/inet`) remaps `KEY_F13`–`KEY_F20` away from literal `F13`–`F20` keysyms (`XF86Tools`, `XF86Launch5`–`9`, `F19`, `XF86AudioMicMute`). Binding directly by XKB keycode (`evdev + 8`) bypasses that remapping cleanly across all layouts, and `config.unbind_f20_micmute = true` unbinds `XF86AudioMicMute` so `CUT` (`F20`) does not collide with `conf.d/regular/binds.lua`.

| Physical Keycap | Slot | Onboard HID | XKB Code | Default Action | `Shift + Key` Companion |
| :--- | :---: | :---: | :---: | :--- | :--- |
| `M1` | `17` | `F13` | `code:191` | Toggle special scratchpad (`special:first`) | Move active window to `special:first` |
| `M2` | `35` | `F14` | `code:192` | Clipboard history picker (`HLDE.apps.clipboard`) | — |
| `M3` | `53` | `F15` | `code:193` | Area screenshot (`HLDE.apps.screenshot`) | — |
| `M4` | `71` | `F16` | `code:194` | Enter `c989m` resize & keyboard control submap | — |
| `SELECT_ALL` | `90` | `F17` | `code:195` | App launcher (`HLDE.apps.menu`) | — |
| `COPY` | `18` | `F18` | `code:196` | Color picker to clipboard (`hyprpicker -a`) | — |
| `PASTE` | `36` | `F19` | `code:197` | Toggle floating window | Toggle pin floating window |
| `CUT` | `54` | `F20` | `code:198` | Lock screen (`HLDE.apps.lockscreen`) | Close active window |

All defaults and commented alternatives (e.g. terminal on `F13`, fullscreen on `F19`, single-tap close on `F20`) are easy to edit in the top of `hypr/c989m.lua`.

## `c989m` Submap Reference

Press **`F16` (`M4`)** to enter the `c989m` submap. When `config.sync_submap_rgb = true` (default), entering the submap shifts the keyboard backlight to `config.colors.submap` (matugen `error` / `#ffb4ab` by default) via the `keybinds.submap` Lua event, and exiting restores `config.colors.normal` (matugen `primary` / `#93cdf6`).

| Key(s) | Action |
| :--- | :--- |
| `Escape` / `Return` / `F16` | Exit `c989m` submap (`hl.dsp.submap("reset")`) |
| `left` / `right` / `up` / `down` | Resize active window by `40px` (repeating) |
| `h` / `j` / `k` / `l` | Vim-style resize active window by `40px` (repeating) |
| `Shift` + arrows or `h,j,k,l` | Fine-grained resize by `10px` (repeating) |
| `f` | Toggle floating on active window |
| `c` | Center active floating window |
| `0` | Keyboard LEDs off (`c989mctl rgb -b 0`) |
| `1` / `2` / `3` / `4` | Keyboard brightness presets (`1`, `3`, `5`, `6` of `6`) |
| `s` | Apply static matugen primary color & exit submap |
| `u` | Switch to onboard per-key User Define mode & exit submap |
| `p` | Apply declarative profile (`~/.config/c989m/profile.toml` or `examples/profile.toml`) & exit submap |

If you explicitly trigger `s`, `u`, or `p` inside the submap, exiting the submap preserves your chosen mode instead of overwriting it with the normal static color.

## Floating Window Rule for `c989m-gui`

By default, `hypr/c989m.lua` registers a Hyprland 0.57.2+ `hl.window_rule` (`c989m-gui-float`) so the native configurator (`c989m-gui`) opens as a centered floating window at its natural `1280×800` layout size instead of getting squished by tiling layouts. It matches class `^(c989m-gui|Cloud Nine C989M)$` (covering both Wayland `app_id = "c989m-gui"` and earlier builds).

Configurable options in `hypr/c989m.lua`:

- `config.float_gui` (default: `true`) — set to `false` if you prefer tiling `c989m-gui`.
- `config.gui_size` (default: `{ 1280, 800 }`) — floating window width and height in pixels.

**Standalone `hyprland.conf` equivalent (Hyprland 0.53+, non-Lua configs):**

```ini
windowrule = match:class ^(c989m-gui|Cloud Nine C989M)$, float on
windowrule = match:class ^(c989m-gui|Cloud Nine C989M)$, size 1280 800
windowrule = match:class ^(c989m-gui|Cloud Nine C989M)$, center on
```

## HID Concurrency (`flock`) & Unplug Safety

`hypr/c989m-hook.sh` wraps every `c989mctl` call launched by Hyprland:

- **Serialized I/O:** Acquires `flock -w 5` on `${XDG_RUNTIME_DIR:-/tmp}/c989mctl.lock` before opening `/dev/hidraw*`. Rapidly toggling `F16` → `Escape` → `F16` queues cleanly rather than racing on the SONiX `04 18` HID session state machine.
- **Fault-tolerant no-op:** If the C989M is unplugged or `c989mctl` is unavailable, the hook exits `0` quietly so Hyprland never stalls or logs errors.
- **Debugging:** Run with `C989M_HOOK_DEBUG=1 C989M_HOOK_STRICT=1 hypr/c989m-hook.sh status` (or set `C989M_HOOK_LOG=/tmp/c989m-hook.log`) to inspect errors.

## SPI Flash Wear Notes

On SONiX firmware `1.82.0.0`, `c989mctl` commits lighting changes via command `04 f0`, which writes to onboard SPI flash:

- Explicit submap enter/exit hooks and manual `0`–`4` / `s` / `u` / `p` keybinds are low-frequency and safe for flash endurance.
- `config.sync_matugen_on_start` defaults to `false` so Hyprland restarts do not write SPI flash unless you opt in.
- Unrelated Hyprland submaps are ignored (`in_c989m_submap` guard) so they never trigger unnecessary writes.
- Do **not** drive high-FPS animations or `window.active` focus-change hooks through `c989mctl`.
