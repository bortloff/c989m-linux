#!/usr/bin/env bash
# c989m-hook.sh — Serialized, fault-tolerant wrapper around `c989mctl` for Hyprland hooks.
#
# Why this wrapper exists:
#   1. Serializes concurrent HID Feature Report sessions with `flock` so rapid
#      submap toggles (e.g. F16 -> Escape -> F16) never race on `/dev/hidraw*`.
#   2. Resolves `c989mctl` from $C989MCTL, $PATH, ~/.local/bin, or the repo root.
#   3. Exits 0 cleanly if the keyboard is unplugged or `c989mctl` is unavailable,
#      so Hyprland hooks never stall or produce error noise.
#
# Environment variables (optional):
#   C989MCTL            Explicit path to the c989mctl executable.
#   C989M_LOCK_FILE     Override flock path (default: $XDG_RUNTIME_DIR/c989mctl.lock
#                       or /tmp/c989mctl-<uid>.lock when XDG_RUNTIME_DIR is unset).
#   C989M_LOCK_TIMEOUT  Seconds to wait for the lock (default: 5).
#   C989M_HOOK_LOG      Append timestamped diagnostics to this file when set.
#   C989M_HOOK_DEBUG    Set to 1 to emit diagnostics to stderr.
#   C989M_HOOK_STRICT   Set to 1 to propagate non-zero exit codes instead of no-op.

set -u

log_msg() {
    local msg="[c989m-hook] $*"
    if [[ "${C989M_HOOK_DEBUG:-0}" == "1" ]]; then
        printf '%s\n' "$msg" >&2
    fi
    if [[ -n "${C989M_HOOK_LOG:-}" ]]; then
        printf '%s %s\n' "$(date -Iseconds 2>/dev/null || echo 'now')" "$msg" >> "$C989M_HOOK_LOG" 2>/dev/null || true
    fi
}

fail_or_noop() {
    local rc="$1"
    shift
    log_msg "$*"
    if [[ "${C989M_HOOK_STRICT:-0}" == "1" ]]; then
        exit "$rc"
    fi
    exit 0
}

if [[ "$#" -eq 0 ]]; then
    exit 0
fi

resolve_c989mctl() {
    if [[ -n "${C989MCTL:-}" ]]; then
        if [[ -x "$C989MCTL" ]]; then
            printf '%s\n' "$C989MCTL"
            return 0
        fi
        return 1
    fi

    if command -v c989mctl >/dev/null 2>&1; then
        command -v c989mctl
        return 0
    fi

    if [[ -n "${HOME:-}" && -x "${HOME}/.local/bin/c989mctl" ]]; then
        printf '%s\n' "${HOME}/.local/bin/c989mctl"
        return 0
    fi

    local self_path script_dir repo_bin
    self_path="$(readlink -f "${BASH_SOURCE[0]}" 2>/dev/null || printf '%s' "${BASH_SOURCE[0]}")"
    script_dir="$(dirname "$self_path")"
    repo_bin="${script_dir}/../c989mctl"
    if [[ -x "$repo_bin" ]]; then
        printf '%s\n' "$repo_bin"
        return 0
    fi

    return 1
}

if ! BIN="$(resolve_c989mctl)"; then
    fail_or_noop 127 "c989mctl not found (checked C989MCTL, PATH, ~/.local/bin, repo root)"
fi

if [[ -n "${C989M_LOCK_FILE:-}" ]]; then
    LOCK_FILE="$C989M_LOCK_FILE"
elif [[ -n "${XDG_RUNTIME_DIR:-}" ]]; then
    LOCK_FILE="${XDG_RUNTIME_DIR}/c989mctl.lock"
else
    LOCK_FILE="/tmp/c989mctl-${UID:-$(id -u)}.lock"
fi
LOCK_TIMEOUT="${C989M_LOCK_TIMEOUT:-5}"

run_c989mctl() {
    local out rc=0
    if [[ "${C989M_HOOK_DEBUG:-0}" == "1" ]]; then
        "$BIN" "$@" || rc=$?
    else
        out="$("$BIN" "$@" 2>&1)" || rc=$?
        if [[ "$rc" -ne 0 && -n "$out" ]]; then
            log_msg "c989mctl exited ${rc}: ${out}"
        fi
    fi
    return "$rc"
}

if command -v flock >/dev/null 2>&1; then
    lock_parent="$(dirname "$LOCK_FILE")"
    if [[ -n "$lock_parent" && ! -d "$lock_parent" ]]; then
        mkdir -p "$lock_parent" 2>/dev/null || true
    fi
    old_umask="$(umask)"
    umask 077
    open_rc=0
    exec 9>>"$LOCK_FILE" 2>/dev/null || open_rc=$?
    umask "$old_umask"
    if [[ "$open_rc" -ne 0 ]]; then
        fail_or_noop 1 "failed to open lock file: ${LOCK_FILE}"
    fi
    if ! flock -w "$LOCK_TIMEOUT" 9; then
        fail_or_noop 1 "timed out after ${LOCK_TIMEOUT}s waiting for lock: ${LOCK_FILE}"
    fi
    export C989M_LOCK_HELD=1
fi

rc=0
run_c989mctl "$@" || rc=$?
if [[ "$rc" -ne 0 ]]; then
    fail_or_noop "$rc" "command failed (rc=${rc}): $BIN $*"
fi

exit 0
