-- Cloud Nine C989M (ErgoFS) — Hyprland 0.57.2+ Lua Integration
--
-- Drop-in module for vaxby's `hyprland-de` (`~/.config/hypr/hyprland.lua` auto-loads
-- everything matching `./custom.d/regular/*.lua`). Also works on standalone Hyprland
-- Lua configs (falls back cleanly when the `HLDE` global table is absent).
--
-- Activation (symlink or copy — never touches conf.d/):
--   ln -s /path/to/c989m-linux/hypr/c989m.lua \
--         ~/.config/hypr/custom.d/regular/c989m.lua
--
-- Onboard keymap prerequisite (`PROTOCOL.md` / `examples/profile.toml`):
--   Left column flashed to F13–F20 on Top layer (`0x10`) with the HID-BPF
--   descriptor fixup installed (`bpf/0010-CloudNine__C989M.bpf.c`):
--     M1=17->F13  M2=35->F14  M3=53->F15  M4=71->F16
--     SELECT_ALL=90->F17  COPY=18->F18  PASTE=36->F19  CUT=54->F20

local hlde = _G.HLDE or {}
local hlde_apps = hlde.apps or {}
local home = os.getenv("HOME") or ""

local function raw_color(name, fallback)
    if type(hlde.raw_color) == "function" then
        return hlde.raw_color(name, fallback)
    end
    return fallback
end

local function sanitize_hex(hex, fallback)
    if type(hex) ~= "string" then
        return fallback
    end
    local clean = hex:gsub("^#", "")
    if clean:match("^%x%x%x%x%x%x$") then
        return clean:lower()
    end
    return fallback
end

local function file_exists(path)
    if type(path) ~= "string" or path == "" then
        return false
    end
    local f = io.open(path, "r")
    if f then
        local data, err = f:read(0)
        f:close()
        return data ~= nil or err == nil
    end
    return false
end

local function shell_quote(arg)
    return "'" .. tostring(arg):gsub("'", "'\\''") .. "'"
end

local function detect_script_dir()
    if type(debug) == "table" and type(debug.getinfo) == "function" then
        local info = debug.getinfo(1, "S")
        if info and type(info.source) == "string" and info.source:sub(1, 1) == "@" then
            local src = info.source:sub(2)
            local resolved = src
            if type(io) == "table" and type(io.popen) == "function" then
                local p = io.popen("readlink -f " .. shell_quote(src) .. " 2>/dev/null")
                if p then
                    local out = p:read("*l")
                    p:close()
                    if type(out) == "string" and out ~= "" then
                        resolved = out
                    end
                end
            end
            local dir = resolved:match("^(.*)/[^/]+$")
            if dir and dir ~= "" then
                return dir
            end
            local fallback_dir = src:match("^(.*)/[^/]+$")
            if fallback_dir and fallback_dir ~= "" then
                return fallback_dir
            end
        end
    end
    return nil
end

local script_dir = detect_script_dir()

--------------------------------------------------------------------------------
-- User Configuration (tweak these values freely)
--------------------------------------------------------------------------------
local config = {
    -- Path to `c989m-hook.sh` (recommended: serializes HID access with `flock`
    -- and no-ops cleanly if the keyboard is unplugged).
    -- Leave nil to auto-detect alongside this file, in ~/.local/bin, or in the repo.
    hook_script = nil,

    -- `c989mctl` executable name or explicit path.
    -- When left as "c989mctl", resolves from PATH, ~/.local/bin/c989mctl, or the repo.
    c989mctl = "c989mctl",

    -- Declarative profile applied by pressing `p` inside the `c989m` submap.
    -- Falls back to `<repo>/examples/profile.toml` if this file does not exist yet.
    profile_path = home .. "/.config/c989m/profile.toml",

    -- Hyprland submap name entered via F16 (M4).
    submap_name = "c989m",

    -- Resize increments (pixels) inside the `c989m` submap.
    resize_step = 40,
    fine_resize_step = 10,

    -- Update keyboard RGB automatically when entering/exiting the `c989m` submap.
    --
    -- SPI FLASH WEAR NOTE:
    --   SONiX `04 f0` commits lighting updates to onboard SPI flash. Explicit
    --   submap enter/exit transitions are low-frequency and safe; never drive
    --   high-FPS animations or per-window-focus loops through `c989mctl`.
    --   Set to `false` if you prefer zero automatic flash writes.
    sync_submap_rgb = true,

    -- Sync matugen primary color once on `hyprland.start`.
    -- Disabled by default to avoid an SPI flash write on every compositor start.
    sync_matugen_on_start = false,

    -- Show brief native Hyprland notifications for submap & lighting actions.
    notifications = true,

    -- On Linux XKB `inet(evdev)`, F20 (code:198) maps to `XF86AudioMicMute`,
    -- which `conf.d/regular/binds.lua` binds to mic-mute. Set true to unbind
    -- that keysym so CUT (F20) only triggers your C989M action.
    unbind_f20_micmute = true,

    -- Float `c989m-gui` by default at its natural layout size (centered) so
    -- tiling layouts do not squish the keyboard canvas.
    float_gui = true,
    gui_size = { 1280, 800 },

    -- RGB colors (6-digit hex, no leading `#`).
    -- Reads live matugen palette from `HLDE.raw_color(...)` with safe fallbacks.
    colors = {
        normal = sanitize_hex(raw_color("primary", "93cdf6"), "93cdf6"),
        submap = sanitize_hex(raw_color("error", "ffb4ab"), "ffb4ab"),
        -- Example static override:
        -- submap = "ffaa00",
    },

    -- App commands (inherits `HLDE.apps.*` when running under hyprland-de).
    apps = {
        terminal = hlde_apps.terminal or "kitty",
        menu = hlde_apps.menu or "hyprlauncher",
        clipboard = hlde_apps.clipboard or "cliphist list | hyprlauncher --dmenu | cliphist decode | wl-copy",
        screenshot = hlde_apps.screenshot or "grimblast --freeze --notify copysave area",
        lockscreen = hlde_apps.lockscreen or "hyprlock",
        colorpicker = "hyprpicker -a",
    },
}

--------------------------------------------------------------------------------
-- Helpers: Hook / Binary Resolution & Safe Async Invocation
--------------------------------------------------------------------------------
local function first_existing(...)
    local n = select("#", ...)
    for i = 1, n do
        local path = select(i, ...)
        if file_exists(path) then
            return path
        end
    end
    return nil
end

local function resolve_hook_script()
    return first_existing(
        config.hook_script,
        script_dir and (script_dir .. "/c989m-hook.sh") or nil,
        home ~= "" and (home .. "/.local/bin/c989m-hook.sh") or nil,
        home ~= "" and (home .. "/.config/hypr/custom.d/regular/c989m-hook.sh") or nil,
        "/usr/share/c989m-linux/hypr/c989m-hook.sh"
    )
end

local function resolve_c989mctl()
    if config.c989mctl and config.c989mctl ~= "c989mctl" then
        return config.c989mctl
    end
    return first_existing(
        home ~= "" and (home .. "/.local/bin/c989mctl") or nil,
        script_dir and (script_dir .. "/../c989mctl") or nil
    ) or "c989mctl"
end

local function resolve_profile_path()
    return first_existing(
        config.profile_path,
        script_dir and (script_dir .. "/../examples/profile.toml") or nil
    ) or config.profile_path
end

local hook_script = resolve_hook_script()
local c989mctl_bin = resolve_c989mctl()

local function build_c989m_cmd(args)
    local quoted = {}
    for i = 1, #args do
        quoted[i] = shell_quote(args[i])
    end
    local arg_str = table.concat(quoted, " ")

    if hook_script then
        local env_prefix = ""
        if config.c989mctl and config.c989mctl ~= "c989mctl" then
            env_prefix = "C989MCTL=" .. shell_quote(config.c989mctl) .. " "
        end
        return env_prefix .. shell_quote(hook_script) .. " " .. arg_str
    end

    -- Fallback when c989m.lua is copied standalone without c989m-hook.sh:
    -- still serialize with flock if present and ignore errors if unplugged.
    local bin = shell_quote(c989mctl_bin)
    return 'if command -v flock >/dev/null 2>&1; then '
        .. 'lock="${C989M_LOCK_FILE:-${XDG_RUNTIME_DIR:+${XDG_RUNTIME_DIR}/c989mctl.lock}}"; '
        .. 'lock="${lock:-/tmp/c989mctl-$(id -u).lock}"; '
        .. 'C989M_LOCK_HELD=1 flock -w 5 "$lock" ' .. bin .. " " .. arg_str .. " >/dev/null 2>&1 || true; "
        .. "else "
        .. bin .. " " .. arg_str .. " >/dev/null 2>&1 || true; "
        .. "fi"
end

local function run_c989m(args)
    hl.exec_cmd(build_c989m_cmd(args))
end

local function notify(text, icon)
    if not config.notifications then
        return
    end
    if hl.notification and type(hl.notification.create) == "function" then
        hl.notification.create({
            text = text,
            timeout = 2200,
            icon = icon or "info",
        })
    end
end

--------------------------------------------------------------------------------
-- Left-Column Macro & Edit Keybinds (F13–F20 via XKB keycodes code:191–code:198)
--
-- WHY `code:191`–`code:198` INSTEAD OF `"F13"`–`"F20"`?
--   Standard Linux XKB (`symbols/inet`) remaps evdev KEY_F13..KEY_F20 away from
--   literal F13..F20 keysyms:
--     F13 (code:191) -> XF86Tools       F17 (code:195) -> XF86Launch8
--     F14 (code:192) -> XF86Launch5     F18 (code:196) -> XF86Launch9
--     F15 (code:193) -> XF86Launch6     F19 (code:197) -> F19
--     F16 (code:194) -> XF86Launch7     F20 (code:198) -> XF86AudioMicMute
--   Binding by XKB keycode (`evdev + 8`) matches the physical key regardless of
--   XKB layout/inet remapping!
--------------------------------------------------------------------------------
local KEYS = {
    F13 = "code:191", -- M1 (slot 17)         evdev 183 / XKB <FK13>
    F14 = "code:192", -- M2 (slot 35)         evdev 184 / XKB <FK14>
    F15 = "code:193", -- M3 (slot 53)         evdev 185 / XKB <FK15>
    F16 = "code:194", -- M4 (slot 71)         evdev 186 / XKB <FK16>
    F17 = "code:195", -- SELECT_ALL (slot 90) evdev 187 / XKB <FK17>
    F18 = "code:196", -- COPY (slot 18)       evdev 188 / XKB <FK18>
    F19 = "code:197", -- PASTE (slot 36)      evdev 189 / XKB <FK19>
    F20 = "code:198", -- CUT (slot 54)        evdev 190 / XKB <FK20>
}

if config.unbind_f20_micmute and type(hl.unbind) == "function" then
    hl.unbind("XF86AudioMicMute")
end

-- M1 (slot 17 -> F13 / code:191): Toggle special scratchpad workspace (`special:first`)
-- Alternative: hl.dsp.exec_cmd(config.apps.terminal)
hl.bind(KEYS.F13, hl.dsp.workspace.toggle_special("first"), {
    description = "C989M M1: Toggle scratchpad workspace",
})
hl.bind("SHIFT + " .. KEYS.F13, hl.dsp.window.move({ workspace = "special:first", follow = false }), {
    description = "C989M Shift+M1: Move window to scratchpad",
})

-- M2 (slot 35 -> F14 / code:192): Clipboard history picker
hl.bind(KEYS.F14, hl.dsp.exec_cmd(config.apps.clipboard), {
    description = "C989M M2: Clipboard history",
})

-- M3 (slot 53 -> F15 / code:193): Area screenshot (freeze + copy & save)
hl.bind(KEYS.F15, hl.dsp.exec_cmd(config.apps.screenshot), {
    description = "C989M M3: Area screenshot",
})

-- M4 (slot 71 -> F16 / code:194): Enter `c989m` resize & keyboard control submap
hl.bind(KEYS.F16, hl.dsp.submap(config.submap_name), {
    description = "C989M M4: Enter c989m control submap",
})

-- SELECT_ALL (slot 90 -> F17 / code:195): Application launcher
-- Alternative: hl.dsp.window.float({ action = "toggle" })
hl.bind(KEYS.F17, hl.dsp.exec_cmd(config.apps.menu), {
    description = "C989M SELECT_ALL: App launcher",
})

-- COPY (slot 18 -> F18 / code:196): Screen color picker (copies hex to clipboard)
-- Alternative: hl.dsp.window.float({ action = "toggle" })
hl.bind(KEYS.F18, hl.dsp.exec_cmd(config.apps.colorpicker), {
    description = "C989M COPY: Pick color to clipboard (hyprpicker)",
})

-- PASTE (slot 36 -> F19 / code:197): Toggle floating window (+ Shift to pin floating window)
-- Alternative: hl.dsp.window.fullscreen({ mode = "fullscreen" })
hl.bind(KEYS.F19, hl.dsp.window.float({ action = "toggle" }), {
    description = "C989M PASTE: Toggle floating window",
})
hl.bind("SHIFT + " .. KEYS.F19, hl.dsp.window.pin({ action = "toggle" }), {
    description = "C989M Shift+PASTE: Toggle pin floating window",
})

-- CUT (slot 54 -> F20 / code:198): Lock screen (+ Shift to close active window safely)
-- Alternative (single-tap close): hl.dsp.window.close()
hl.bind(KEYS.F20, hl.dsp.exec_cmd(config.apps.lockscreen), {
    description = "C989M CUT: Lock screen",
})
hl.bind("SHIFT + " .. KEYS.F20, hl.dsp.window.close(), {
    description = "C989M Shift+CUT: Close active window",
})

--------------------------------------------------------------------------------
-- `c989m` Submap: Window Resize + Onboard Keyboard Lighting Control
--------------------------------------------------------------------------------
local in_c989m_submap = false
local rgb_overridden_in_submap = false

local function apply_lighting_and_exit(args, label)
    return function()
        rgb_overridden_in_submap = true
        run_c989m(args)
        notify(label, "ok")
        hl.dispatch(hl.dsp.submap("reset"))
    end
end

local function set_brightness(level, label)
    return function()
        run_c989m({ "rgb", "-b", tostring(level) })
        notify("C989M brightness: " .. label, "info")
    end
end

hl.define_submap(config.submap_name, function()
    local step = config.resize_step
    local fine = config.fine_resize_step

    -- Exit submap
    hl.bind("Escape", hl.dsp.submap("reset"), { description = "Exit c989m submap" })
    hl.bind("Return", hl.dsp.submap("reset"), { description = "Exit c989m submap" })
    hl.bind(KEYS.F16, hl.dsp.submap("reset"), { description = "Exit c989m submap (M4 toggle)" })

    -- Window resize: Arrow keys & Vim hjkl (repeating)
    hl.bind("left", hl.dsp.window.resize({ x = -step, y = 0, relative = true }), {
        repeating = true,
        description = "Resize window left",
    })
    hl.bind("right", hl.dsp.window.resize({ x = step, y = 0, relative = true }), {
        repeating = true,
        description = "Resize window right",
    })
    hl.bind("up", hl.dsp.window.resize({ x = 0, y = -step, relative = true }), {
        repeating = true,
        description = "Resize window up",
    })
    hl.bind("down", hl.dsp.window.resize({ x = 0, y = step, relative = true }), {
        repeating = true,
        description = "Resize window down",
    })

    hl.bind("h", hl.dsp.window.resize({ x = -step, y = 0, relative = true }), {
        repeating = true,
        description = "Resize window left (Vim)",
    })
    hl.bind("l", hl.dsp.window.resize({ x = step, y = 0, relative = true }), {
        repeating = true,
        description = "Resize window right (Vim)",
    })
    hl.bind("k", hl.dsp.window.resize({ x = 0, y = -step, relative = true }), {
        repeating = true,
        description = "Resize window up (Vim)",
    })
    hl.bind("j", hl.dsp.window.resize({ x = 0, y = step, relative = true }), {
        repeating = true,
        description = "Resize window down (Vim)",
    })

    -- Fine-grained window resize (Shift + arrows / hjkl)
    hl.bind("SHIFT + left", hl.dsp.window.resize({ x = -fine, y = 0, relative = true }), {
        repeating = true,
        description = "Fine resize window left",
    })
    hl.bind("SHIFT + right", hl.dsp.window.resize({ x = fine, y = 0, relative = true }), {
        repeating = true,
        description = "Fine resize window right",
    })
    hl.bind("SHIFT + up", hl.dsp.window.resize({ x = 0, y = -fine, relative = true }), {
        repeating = true,
        description = "Fine resize window up",
    })
    hl.bind("SHIFT + down", hl.dsp.window.resize({ x = 0, y = fine, relative = true }), {
        repeating = true,
        description = "Fine resize window down",
    })
    hl.bind("SHIFT + h", hl.dsp.window.resize({ x = -fine, y = 0, relative = true }), {
        repeating = true,
        description = "Fine resize window left (Vim)",
    })
    hl.bind("SHIFT + l", hl.dsp.window.resize({ x = fine, y = 0, relative = true }), {
        repeating = true,
        description = "Fine resize window right (Vim)",
    })
    hl.bind("SHIFT + k", hl.dsp.window.resize({ x = 0, y = -fine, relative = true }), {
        repeating = true,
        description = "Fine resize window up (Vim)",
    })
    hl.bind("SHIFT + j", hl.dsp.window.resize({ x = 0, y = fine, relative = true }), {
        repeating = true,
        description = "Fine resize window down (Vim)",
    })

    -- Quick window utilities
    hl.bind("f", hl.dsp.window.float({ action = "toggle" }), {
        description = "Toggle floating window",
    })
    hl.bind("c", hl.dsp.window.center(), {
        description = "Center floating window",
    })

    -- C989M keyboard brightness presets (0=off, 1=low, 2=med, 3=high, 4=max)
    hl.bind("0", set_brightness(0, "off (0/6)"), { description = "C989M LEDs off" })
    hl.bind("1", set_brightness(1, "low (1/6)"), { description = "C989M brightness 1/6" })
    hl.bind("2", set_brightness(3, "medium (3/6)"), { description = "C989M brightness 3/6" })
    hl.bind("3", set_brightness(5, "high (5/6)"), { description = "C989M brightness 5/6" })
    hl.bind("4", set_brightness(6, "max (6/6)"), { description = "C989M brightness 6/6" })

    -- C989M lighting mode / profile switches (preserve chosen mode on exit)
    hl.bind("s", apply_lighting_and_exit(
        { "rgb", "-m", "static", "-c", config.colors.normal },
        "C989M: static matugen primary (#" .. config.colors.normal .. ")"
    ), { description = "C989M: Static matugen primary color" })

    hl.bind("u", apply_lighting_and_exit(
        { "rgb", "-m", "user" },
        "C989M: per-key User Define mode"
    ), { description = "C989M: Per-key User mode" })

    hl.bind("p", function()
        local profile = resolve_profile_path()
        if not file_exists(profile) then
            notify("C989M: profile not found: " .. tostring(profile), "warn")
            return
        end
        rgb_overridden_in_submap = true
        run_c989m({ "profile", "apply", profile })
        notify("C989M: applied profile " .. profile, "ok")
        hl.dispatch(hl.dsp.submap("reset"))
    end, { description = "C989M: Apply declarative profile" })
end)

--------------------------------------------------------------------------------
-- Event Hooks: Submap RGB Visual Indicator & Optional Startup Matugen Sync
--------------------------------------------------------------------------------
hl.on("keybinds.submap", function(arg)
    local submap_name = type(arg) == "string" and arg
        or (type(hl.get_current_submap) == "function" and hl.get_current_submap() or "")
    if submap_name == config.submap_name then
        if not in_c989m_submap then
            in_c989m_submap = true
            rgb_overridden_in_submap = false
            notify("C989M submap: arrows/hjkl resize | 0-4 bri | s/u/p rgb | Esc exit", "hint")
            if config.sync_submap_rgb then
                run_c989m({ "rgb", "-m", "static", "-c", config.colors.submap })
            end
        end
    elseif in_c989m_submap then
        in_c989m_submap = false
        if config.sync_submap_rgb and not rgb_overridden_in_submap then
            run_c989m({ "rgb", "-m", "static", "-c", config.colors.normal })
        end
        rgb_overridden_in_submap = false
    end
end)

if config.sync_matugen_on_start then
    hl.on("hyprland.start", function()
        run_c989m({ "rgb", "-m", "static", "-c", config.colors.normal })
    end)
end

--------------------------------------------------------------------------------
-- Window Rules: Float `c989m-gui` Cleanly at Its Natural Layout Size
--------------------------------------------------------------------------------
local gui_window_rule = nil
if config.float_gui and type(hl.window_rule) == "function" then
    local gui_w = math.floor((type(config.gui_size) == "table" and tonumber(config.gui_size[1])) or 1280)
    local gui_h = math.floor((type(config.gui_size) == "table" and tonumber(config.gui_size[2])) or 800)
    gui_window_rule = hl.window_rule({
        name = "c989m-gui-float",
        match = { class = "^(c989m-gui|Cloud Nine C989M)$" },
        float = true,
        size = string.format("%d %d", gui_w, gui_h),
        center = true,
    })
end

return {
    config = config,
    script_dir = script_dir,
    hook_script = hook_script,
    c989mctl = c989mctl_bin,
    file_exists = file_exists,
    build_c989m_cmd = build_c989m_cmd,
    gui_window_rule = gui_window_rule,
}
