"""Tests for Hyprland Lua integration (hypr/c989m.lua & hypr/c989m-hook.sh)."""

from __future__ import annotations

import os
import pathlib
import re
import shutil
import stat
import subprocess
import tempfile
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
HYPR_DIR = REPO_ROOT / "hypr"
LUA_FILE = HYPR_DIR / "c989m.lua"
HOOK_FILE = HYPR_DIR / "c989m-hook.sh"
HL_META_FILE = pathlib.Path("/usr/share/hypr/stubs/hl.meta.lua")


def _strip_lua_comments(src: str) -> str:
    """Remove Lua single-line (`-- ...`) comments while preserving line structure."""
    # Strip long comments --[[ ... ]] first, then single-line comments
    src = re.sub(r"--\[\[.*?\]\]", "", src, flags=re.DOTALL)
    lines = []
    for line in src.splitlines():
        # Naive but safe for our file: drop `--` outside quotes
        in_sq = False
        in_dq = False
        escaped = False
        cut = len(line)
        for i, ch in enumerate(line):
            if escaped:
                escaped = False
                continue
            if ch == "\\" and (in_sq or in_dq):
                escaped = True
                continue
            if ch == "'" and not in_dq:
                in_sq = not in_sq
            elif ch == '"' and not in_sq:
                in_dq = not in_dq
            elif ch == "-" and not in_sq and not in_dq and i + 1 < len(line) and line[i + 1] == "-":
                cut = i
                break
        lines.append(line[:cut])
    return "\n".join(lines)


def _parse_hl_meta_symbols(meta_text: str) -> tuple[set[str], set[str]]:
    """Extract valid `hl.*` dotted symbol paths and `HL.EventName` literals from hl.meta.lua."""
    classes: dict[str, dict[str, str]] = {}
    events: set[str] = set()

    current_class: str | None = None
    in_event_alias = False

    for line in meta_text.splitlines():
        stripped = line.strip()
        if stripped.startswith("---@alias HL.EventName"):
            in_event_alias = True
            current_class = None
            continue
        if in_event_alias:
            m = re.match(r'^---\|\s*"([^"]+)"', stripped)
            if m:
                events.add(m.group(1))
                continue
            in_event_alias = False

        m_cls = re.match(r"^---@class\s+(HL\.[A-Za-z0-9_.]+)", stripped)
        if m_cls:
            current_class = m_cls.group(1)
            classes.setdefault(current_class, {})
            continue

        if current_class:
            m_fld = re.match(r"^---@field\s+([A-Za-z_][A-Za-z0-9_]*)\s+(.+)$", stripped)
            if m_fld:
                classes[current_class][m_fld.group(1)] = m_fld.group(2).strip()
                continue
            if stripped.startswith("local ") or stripped == "":
                current_class = None

        # Top-level methods like `function __HL_API.on(event, cb) end`
        m_fn = re.match(r"^function\s+__HL_API\.([A-Za-z_][A-Za-z0-9_]*)\s*\(", stripped)
        if m_fn:
            classes.setdefault("HL.API", {})[m_fn.group(1)] = "fun(...)"

    valid_paths: set[str] = set()

    def walk(cls_name: str, prefix: str) -> None:
        for field_name, field_type in classes.get(cls_name, {}).items():
            full = f"{prefix}.{field_name}"
            valid_paths.add(full)
            # If field_type references another HL.* namespace class, recurse into it
            if field_type in classes:
                walk(field_type, full)

    walk("HL.API", "hl")
    return valid_paths, events


class TestHyprlandLuaIntegration(unittest.TestCase):
    def test_files_exist(self) -> None:
        self.assertTrue(LUA_FILE.is_file(), f"Missing {LUA_FILE}")
        self.assertTrue(HOOK_FILE.is_file(), f"Missing {HOOK_FILE}")
        self.assertTrue((HYPR_DIR / "README.md").is_file(), "Missing hypr/README.md")

    def test_lua_syntax(self) -> None:
        luac = shutil.which("luac")
        lua = shutil.which("lua")
        if luac:
            res = subprocess.run([luac, "-p", str(LUA_FILE)], capture_output=True, text=True)
            self.assertEqual(res.returncode, 0, f"luac -p failed:\n{res.stderr}")
        elif lua:
            res = subprocess.run(
                [lua, "-e", f"assert(loadfile({str(LUA_FILE)!r}))"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, f"lua loadfile failed:\n{res.stderr}")
        else:
            self.skipTest("Neither luac nor lua is installed")

    def test_f13_to_f20_all_bound(self) -> None:
        code = _strip_lua_comments(LUA_FILE.read_text(encoding="utf-8"))
        for idx, n in enumerate(range(13, 21)):
            keycode = 191 + idx
            self.assertRegex(
                code,
                rf'\bF{n}\s*=\s*"code:{keycode}"',
                f"Expected KEYS.F{n} mapped to XKB keycode code:{keycode}",
            )
            self.assertRegex(
                code,
                rf'hl\.bind\(\s*KEYS\.F{n}\s*,',
                f"Expected top-level hl.bind for KEYS.F{n} (code:{keycode})",
            )

    def test_hl_api_matches_meta_stubs(self) -> None:
        if not HL_META_FILE.is_file():
            self.skipTest(f"{HL_META_FILE} not present on this host")

        valid_paths, valid_events = _parse_hl_meta_symbols(HL_META_FILE.read_text(encoding="utf-8"))
        self.assertIn("hl.bind", valid_paths)
        self.assertIn("hl.define_submap", valid_paths)
        self.assertIn("hl.window_rule", valid_paths)
        self.assertIn("hl.dsp.submap", valid_paths)
        self.assertIn("keybinds.submap", valid_events)

        code = _strip_lua_comments(LUA_FILE.read_text(encoding="utf-8"))

        used_paths = set(re.findall(r"\bhl(?:\.[A-Za-z_][A-Za-z0-9_]*)+", code))
        self.assertTrue(used_paths, "Expected at least one hl.* API call in c989m.lua")
        unknown = sorted(used_paths - valid_paths)
        self.assertEqual(
            unknown,
            [],
            f"Unknown hl.* symbols not found in {HL_META_FILE}: {unknown}",
        )

        used_events = set(re.findall(r'hl\.on\(\s*"([^"]+)"', code))
        self.assertIn("keybinds.submap", used_events)
        unknown_events = sorted(used_events - valid_events)
        self.assertEqual(
            unknown_events,
            [],
            f"Unknown hl.on events not found in {HL_META_FILE}: {unknown_events}",
        )

    def test_lua_runtime_behavior_with_mock_hl(self) -> None:
        lua = shutil.which("lua")
        if not lua:
            self.skipTest("lua interpreter not installed")

        harness = r"""
local lua_path = arg[1]

local function run_scenario(with_hlde, opts)
    opts = opts or {}
    local provide_window_rule = opts.provide_window_rule ~= false
    local disable_float_gui = opts.disable_float_gui == true

    if with_hlde then
        _G.HLDE = {
            apps = {
                terminal = "kitty",
                menu = "hyprlauncher",
                clipboard = "cliphist list | hyprlauncher --dmenu | cliphist decode | wl-copy",
                screenshot = "grimblast --freeze --notify copysave area",
                lockscreen = "hyprlock",
            },
            raw_color = function(name, fallback)
                local map = { primary = "93cdf6", error = "ffb4ab" }
                return map[name] or fallback
            end,
        }
    else
        _G.HLDE = nil
    end

    local global_binds = {}
    local submap_binds = {}
    local active_submap_def = nil
    local events = {}
    local exec_cmds = {}
    local dispatches = {}
    local notifications = {}
    local window_rules = {}

    local function make_dsp(tag)
        return function(...)
            return { tag = tag, args = { ... } }
        end
    end

    local unbinds = {}
    _G.hl = {
        bind = function(keys, action, bind_opts)
            local target = active_submap_def and submap_binds[active_submap_def] or global_binds
            target[keys] = { action = action, opts = bind_opts or {} }
            return {}
        end,
        unbind = function(key)
            table.insert(unbinds, key)
        end,
        get_current_submap = function()
            return ""
        end,
        define_submap = function(name, fn)
            submap_binds[name] = {}
            active_submap_def = name
            fn()
            active_submap_def = nil
        end,
        dispatch = function(d)
            table.insert(dispatches, d)
        end,
        exec_cmd = function(cmd)
            table.insert(exec_cmds, cmd)
        end,
        on = function(ev, cb)
            events[ev] = events[ev] or {}
            table.insert(events[ev], cb)
            return { remove = function() end, is_active = function() return true end }
        end,
        window_rule = provide_window_rule and function(spec)
            table.insert(window_rules, spec)
            local enabled = spec.enabled ~= false
            return {
                is_enabled = function() return enabled end,
                set_enabled = function(_, v) enabled = v end,
            }
        end or nil,
        dsp = {
            exec_cmd = make_dsp("exec_cmd"),
            submap = make_dsp("submap"),
            window = {
                center = make_dsp("window.center"),
                close = make_dsp("window.close"),
                float = make_dsp("window.float"),
                fullscreen = make_dsp("window.fullscreen"),
                move = make_dsp("window.move"),
                pin = make_dsp("window.pin"),
                resize = make_dsp("window.resize"),
            },
            workspace = {
                toggle_special = make_dsp("workspace.toggle_special"),
            },
        },
        notification = {
            create = function(nopts)
                assert(type(nopts.text) == "string" and #nopts.text > 0)
                assert(type(nopts.timeout) == "number")
                table.insert(notifications, nopts)
                return {}
            end,
        },
    }

    local mod
    if disable_float_gui then
        local f = assert(io.open(lua_path, "r"))
        local src = f:read("*a")
        f:close()
        local patched, count = src:gsub("float_gui%s*=%s*true", "float_gui = false", 1)
        assert(count == 1, "Expected float_gui = true in c989m.lua")
        mod = assert(load(patched, "@" .. lua_path))()
    else
        mod = assert(dofile(lua_path))
    end
    assert(type(mod) == "table")
    assert(mod.config.sync_matugen_on_start == false)
    assert(events["hyprland.start"] == nil, "hyprland.start should not subscribe by default")
    assert(mod.hook_script and mod.hook_script:find("c989m%-hook%.sh$"), "hook_script auto-detected")

    -- Verify float_gui config and registered window rule
    assert(type(mod.config.gui_size) == "table", "Expected config.gui_size table")
    assert(mod.config.gui_size[1] == 1280 and mod.config.gui_size[2] == 800, "Expected default gui_size {1280, 800}")
    if disable_float_gui then
        assert(mod.config.float_gui == false, "Expected float_gui = false")
        assert(#window_rules == 0, "Expected no window rule when float_gui = false")
        assert(mod.gui_window_rule == nil)
    elseif provide_window_rule then
        assert(mod.config.float_gui == true, "Expected float_gui = true by default")
        assert(#window_rules == 1, "Expected exactly 1 registered window rule, got " .. tostring(#window_rules))
        local wr = window_rules[1]
        assert(wr.name == "c989m-gui-float", "Unexpected window rule name: " .. tostring(wr.name))
        assert(type(wr.match) == "table" and wr.match.class == "^(c989m-gui|Cloud Nine C989M)$",
            "Unexpected window rule class matcher: " .. tostring(wr.match and wr.match.class))
        assert(wr.float == true, "Expected float = true")
        assert(wr.size == "1280 800", "Expected size = '1280 800', got " .. tostring(wr.size))
        assert(wr.center == true, "Expected center = true")
        assert(mod.gui_window_rule ~= nil, "Expected gui_window_rule handle returned")
    else
        assert(mod.config.float_gui == true)
        assert(#window_rules == 0)
        assert(mod.gui_window_rule == nil, "Expected nil gui_window_rule when hl.window_rule is absent")
    end

    -- Verify F13..F20 global binds via XKB keycodes code:191..code:198
    assert(unbinds[1] == "XF86AudioMicMute", "Expected XF86AudioMicMute unbind for F20/code:198")
    for code = 191, 198 do
        local k = "code:" .. tostring(code)
        assert(global_binds[k] ~= nil, "Missing global bind for " .. k)
    end
    assert(global_binds["code:194"].action.tag == "submap")
    assert(global_binds["code:194"].action.args[1] == "c989m")

    -- Verify submap binds
    local sm = assert(submap_binds["c989m"], "Missing c989m submap")
    for _, k in ipairs({ "Escape", "Return", "code:194", "left", "right", "up", "down", "h", "j", "k", "l", "0", "1", "2", "3", "4", "s", "u", "p" }) do
        assert(sm[k] ~= nil, "Missing submap bind: " .. k)
    end
    assert(sm["left"].opts.repeating == true)
    assert(sm["h"].opts.repeating == true)

    -- Simulate keybinds.submap event lifecycle
    local submap_cb = assert(events["keybinds.submap"][1])

    -- Unrelated submap must NOT trigger any HID command
    submap_cb("unrelated")
    submap_cb("")
    assert(#exec_cmds == 0, "Unrelated submap should not write SPI flash")

    -- Entering c989m switches RGB to submap color; exiting restores normal color
    submap_cb("c989m")
    assert(#exec_cmds == 1)
    assert(exec_cmds[1]:find("ffb4ab", 1, true), "Expected submap color ffb4ab: " .. exec_cmds[1])
    submap_cb("")
    assert(#exec_cmds == 2)
    assert(exec_cmds[2]:find("93cdf6", 1, true), "Expected normal color 93cdf6: " .. exec_cmds[2])

    -- Entering c989m then explicitly choosing `u` (per-key user mode) must NOT be clobbered on exit
    submap_cb("c989m")
    assert(#exec_cmds == 3)
    sm["u"].action()
    assert(#exec_cmds == 4)
    assert(exec_cmds[4]:find("'rgb' '-m' 'user'", 1, true), "Expected rgb -m user: " .. exec_cmds[4])
    assert(dispatches[#dispatches].tag == "submap" and dispatches[#dispatches].args[1] == "reset")
    submap_cb("")
    assert(#exec_cmds == 4, "Exit after explicit `u` should not overwrite user mode")
end

run_scenario(true)
run_scenario(false)
run_scenario(true, { provide_window_rule = false })
run_scenario(true, { disable_float_gui = true })
print("LUA_HARNESS_OK")
"""
        with tempfile.TemporaryDirectory() as td:
            harness_file = pathlib.Path(td) / "harness.lua"
            harness_file.write_text(harness, encoding="utf-8")
            res = subprocess.run(
                [lua, str(harness_file), str(LUA_FILE)],
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=10,
            )
        self.assertEqual(res.returncode, 0, f"Lua runtime harness failed:\nSTDOUT:\n{res.stdout}\nSTDERR:\n{res.stderr}")
        self.assertIn("LUA_HARNESS_OK", res.stdout)


class TestHyprlandHookScript(unittest.TestCase):
    def test_bash_syntax_and_executable(self) -> None:
        mode = HOOK_FILE.stat().st_mode
        self.assertTrue(bool(mode & stat.S_IXUSR), f"{HOOK_FILE} must be user-executable")

        res = subprocess.run(["bash", "-n", str(HOOK_FILE)], capture_output=True, text=True)
        self.assertEqual(res.returncode, 0, f"bash -n failed:\n{res.stderr}")

    def test_hook_forwards_args_and_handles_spaces(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_path = pathlib.Path(td)
            log_file = td_path / "args.log"
            mock_bin = td_path / "mock_c989mctl"
            mock_bin.write_text(
                f"#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" > {str(log_file)!r}\n",
                encoding="utf-8",
            )
            mock_bin.chmod(0o755)

            env = os.environ.copy()
            env["C989MCTL"] = str(mock_bin)
            env["C989M_LOCK_FILE"] = str(td_path / "test.lock")

            res = subprocess.run(
                [str(HOOK_FILE), "profile", "apply", "/tmp/my profile.toml"],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(
                log_file.read_text(encoding="utf-8").splitlines(),
                ["profile", "apply", "/tmp/my profile.toml"],
            )

    def test_hook_flock_serializes_concurrent_calls(self) -> None:
        if not shutil.which("flock"):
            self.skipTest("flock not installed")

        with tempfile.TemporaryDirectory() as td:
            td_path = pathlib.Path(td)
            trace_file = td_path / "trace.log"
            mock_bin = td_path / "mock_c989mctl"
            mock_bin.write_text(
                "#!/usr/bin/env bash\n"
                f"echo \"START $1\" >> {str(trace_file)!r}\n"
                "sleep 0.2\n"
                f"echo \"END $1\" >> {str(trace_file)!r}\n",
                encoding="utf-8",
            )
            mock_bin.chmod(0o755)

            env = os.environ.copy()
            env["C989MCTL"] = str(mock_bin)
            env["C989M_LOCK_FILE"] = str(td_path / "serial.lock")

            p1 = subprocess.Popen([str(HOOK_FILE), "job1"], env=env)
            p2 = subprocess.Popen([str(HOOK_FILE), "job2"], env=env)
            rc1 = p1.wait(timeout=5)
            rc2 = p2.wait(timeout=5)
            self.assertEqual(rc1, 0)
            self.assertEqual(rc2, 0)

            lines = trace_file.read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(lines), 4, f"Unexpected trace: {lines}")
            # Strictly serialized: first job must END before second job STARTs
            first_job = lines[0].split()[1]
            second_job = lines[2].split()[1]
            self.assertNotEqual(first_job, second_job)
            self.assertEqual(lines, [f"START {first_job}", f"END {first_job}", f"START {second_job}", f"END {second_job}"])

    def test_hook_graceful_noop_when_binary_or_device_missing(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            td_path = pathlib.Path(td)
            lock_path = str(td_path / "noop.lock")

            # 1) Missing binary -> exits 0 normally, 127 under STRICT=1
            env_missing = os.environ.copy()
            env_missing["C989MCTL"] = str(td_path / "does-not-exist")
            env_missing["C989M_LOCK_FILE"] = lock_path

            res = subprocess.run([str(HOOK_FILE), "status"], env=env_missing, capture_output=True, text=True)
            self.assertEqual(res.returncode, 0)

            env_missing["C989M_HOOK_STRICT"] = "1"
            res_strict = subprocess.run([str(HOOK_FILE), "status"], env=env_missing, capture_output=True, text=True)
            self.assertEqual(res_strict.returncode, 127)

            # 2) Unplugged keyboard (mock exits 1) -> exits 0 normally, 1 under STRICT=1
            failing_bin = td_path / "unplugged_c989mctl"
            failing_bin.write_text(
                "#!/usr/bin/env bash\necho 'RuntimeError: C989M (0c45:8006) interface 00 not found under /dev/hidraw*' >&2\nexit 1\n",
                encoding="utf-8",
            )
            failing_bin.chmod(0o755)

            env_unplugged = os.environ.copy()
            env_unplugged["C989MCTL"] = str(failing_bin)
            env_unplugged["C989M_LOCK_FILE"] = lock_path

            res_u = subprocess.run([str(HOOK_FILE), "rgb", "-m", "static"], env=env_unplugged, capture_output=True, text=True)
            self.assertEqual(res_u.returncode, 0)

            env_unplugged["C989M_HOOK_STRICT"] = "1"
            res_u_strict = subprocess.run(
                [str(HOOK_FILE), "rgb", "-m", "static"],
                env=env_unplugged,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res_u_strict.returncode, 1)


if __name__ == "__main__":
    unittest.main()
