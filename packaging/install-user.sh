#!/usr/bin/env bash
# Non-root user installer for c989mctl (Cloud Nine C989M Linux controller).
# Creates/removes a symlink in a user bin directory and runs read-only OS integration checks.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
SOURCE_BIN="${REPO_ROOT}/c989mctl"

PREFIX="${XDG_BIN_HOME:-$HOME/.local/bin}"
DRY_RUN=0
UNINSTALL=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Install or uninstall a non-root symlink for c989mctl into a user bin directory.

Options:
  --prefix DIR   Destination bin directory (default: \${XDG_BIN_HOME:-\$HOME/.local/bin})
  --dry-run      Show what would be changed and run diagnostics without modifying files
  --uninstall    Remove the c989mctl symlink if it points to this repository
  -h, --help     Show this help message and exit
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --prefix)
            if [[ $# -lt 2 || -z "$2" ]]; then
                echo "Error: --prefix requires a directory argument" >&2
                exit 2
            fi
            PREFIX="$2"
            shift 2
            ;;
        --prefix=*)
            PREFIX="${1#--prefix=}"
            if [[ -z "$PREFIX" ]]; then
                echo "Error: --prefix requires a directory argument" >&2
                exit 2
            fi
            shift
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        --uninstall)
            UNINSTALL=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Error: unknown option '$1'" >&2
            usage >&2
            exit 2
            ;;
    esac
done

# Normalize trailing slash (keep "/" intact)
if [[ "$PREFIX" != "/" ]]; then
    PREFIX="${PREFIX%/}"
fi
TARGET_BIN="${PREFIX}/c989mctl"

if [[ ! -f "$SOURCE_BIN" ]]; then
    echo "Error: expected CLI entrypoint not found at ${SOURCE_BIN}" >&2
    exit 1
fi

is_same_target() {
    local link_path="$1"
    local expected="$2"
    local raw_target resolved_target
    raw_target="$(readlink "$link_path" 2>/dev/null || true)"
    if [[ "$raw_target" == "$expected" ]]; then
        return 0
    fi
    resolved_target="$(readlink -f "$link_path" 2>/dev/null || true)"
    [[ -n "$resolved_target" && "$resolved_target" == "$expected" ]]
}

check_path() {
    local dir="$1"
    local resolved_dir
    resolved_dir="$(cd "$dir" 2>/dev/null && pwd -P || printf '%s' "$dir")"
    local entry
    local IFS=':'
    for entry in ${PATH:-}; do
        [[ -z "$entry" ]] && continue
        entry="${entry%/}"
        if [[ "$entry" == "$dir" || "$entry" == "$resolved_dir" ]]; then
            echo "[ok] ${dir} is on PATH"
            return 0
        fi
    done
    echo "[warn] ${dir} is not currently on PATH"
    echo "       Add to your shell profile: export PATH=\"${dir}:\$PATH\""
}

run_diagnostics() {
    echo ""
    echo "OS integration diagnostics (read-only):"

    # 1. Check udev rule for non-root hidraw access
    local udev_etc="${C989M_UDEV_ETC_DIR:-/etc/udev/rules.d}/70-c989m.rules"
    local udev_lib="${C989M_UDEV_LIB_DIR:-/usr/lib/udev/rules.d}/70-c989m.rules"
    if [[ -f "$udev_etc" ]]; then
        echo "[ok] udev rule installed: ${udev_etc}"
    elif [[ -f "$udev_lib" ]]; then
        echo "[ok] udev rule installed: ${udev_lib}"
    else
        echo "[missing] udev rule 70-c989m.rules not found in /etc/udev/rules.d or /usr/lib/udev/rules.d"
        echo "          To enable non-root hidraw access, run manually:"
        echo "            sudo install -Dm644 \"${REPO_ROOT}/udev/70-c989m.rules\" /etc/udev/rules.d/70-c989m.rules"
        echo "            sudo udevadm control --reload-rules"
        echo "            sudo udevadm trigger --subsystem-match=hidraw"
    fi

    # 2. Check HID-BPF descriptor patch for F13-F24
    local bpf_dir="${C989M_BPF_DIR:-/etc/udev-hid-bpf}"
    local bpf_found=""
    if [[ -d "$bpf_dir" ]]; then
        local f
        for f in "$bpf_dir"/*CloudNine__C989M*.bpf.o; do
            if [[ -f "$f" ]]; then
                bpf_found="$f"
                break
            fi
        done
    fi

    if [[ -n "$bpf_found" ]]; then
        echo "[ok] HID-BPF descriptor patch installed: ${bpf_found}"
    else
        echo "[missing] C989M HID-BPF descriptor patch (F13-F24) not found in ${bpf_dir}"
        echo "          Source: ${REPO_ROOT}/bpf/0010-CloudNine__C989M.bpf.c"
        echo "          To install, compile 0010-CloudNine__C989M.bpf.o with udev-hid-bpf and run manually:"
        echo "            sudo udev-hid-bpf install /path/to/0010-CloudNine__C989M.bpf.o"
    fi
}

if [[ "$UNINSTALL" -eq 1 ]]; then
    if [[ ! -e "$TARGET_BIN" && ! -L "$TARGET_BIN" ]]; then
        echo "Nothing to uninstall: ${TARGET_BIN} does not exist."
        exit 0
    fi
    if [[ ! -L "$TARGET_BIN" ]]; then
        echo "Error: refusing to remove non-symlink file ${TARGET_BIN}" >&2
        exit 1
    fi
    if ! is_same_target "$TARGET_BIN" "$SOURCE_BIN"; then
        echo "Error: refusing to remove ${TARGET_BIN} (points to '$(readlink "$TARGET_BIN")', not '${SOURCE_BIN}')" >&2
        exit 1
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] Would remove symlink: ${TARGET_BIN} -> ${SOURCE_BIN}"
    else
        rm "$TARGET_BIN"
        echo "Removed symlink: ${TARGET_BIN}"
    fi
    exit 0
fi

# Install flow
if [[ ! -x "$SOURCE_BIN" ]]; then
    echo "Error: ${SOURCE_BIN} is not executable" >&2
    exit 1
fi

if [[ ! -d "$PREFIX" ]]; then
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] Would create directory: ${PREFIX}"
    else
        mkdir -p "$PREFIX"
    fi
fi

if [[ -L "$TARGET_BIN" ]]; then
    if is_same_target "$TARGET_BIN" "$SOURCE_BIN"; then
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Symlink already up to date: ${TARGET_BIN} -> ${SOURCE_BIN}"
        else
            echo "Symlink already up to date: ${TARGET_BIN} -> ${SOURCE_BIN}"
        fi
    else
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Would update symlink: ${TARGET_BIN} -> ${SOURCE_BIN} (currently $(readlink "$TARGET_BIN"))"
        else
            ln -sfn "$SOURCE_BIN" "$TARGET_BIN"
            echo "Updated symlink: ${TARGET_BIN} -> ${SOURCE_BIN}"
        fi
    fi
elif [[ -e "$TARGET_BIN" ]]; then
    echo "Error: ${TARGET_BIN} already exists and is not a symlink; refusing to overwrite." >&2
    exit 1
else
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] Would create symlink: ${TARGET_BIN} -> ${SOURCE_BIN}"
    else
        ln -s "$SOURCE_BIN" "$TARGET_BIN"
        echo "Installed symlink: ${TARGET_BIN} -> ${SOURCE_BIN}"
    fi
fi

check_path "$PREFIX"
run_diagnostics
