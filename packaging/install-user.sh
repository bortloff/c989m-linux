#!/usr/bin/env bash
# Non-root user installer for c989mctl (and optionally c989m-gui) for the Cloud Nine C989M keyboard.
# Creates/removes symlinks in user directories and runs read-only OS integration checks.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
SOURCE_BIN="${REPO_ROOT}/c989mctl"
SOURCE_GUI_BIN="${C989M_GUI_BIN:-${REPO_ROOT}/rust/target/release/c989m-gui}"
SOURCE_DESKTOP="${REPO_ROOT}/rust/assets/c989m.desktop"

PREFIX="${XDG_BIN_HOME:-$HOME/.local/bin}"
APPLICATIONS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
DRY_RUN=0
UNINSTALL=0
INSTALL_GUI=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Install or uninstall non-root user symlinks for c989mctl (and optionally c989m-gui).

Options:
  --prefix DIR   Destination bin directory (default: \${XDG_BIN_HOME:-\$HOME/.local/bin})
  --gui          Also install/uninstall c989m-gui symlink and desktop launcher
                 (\${XDG_DATA_HOME:-\$HOME/.local/share}/applications/c989m.desktop)
  --dry-run      Show what would be changed and run diagnostics without modifying files
  --uninstall    Remove symlinks installed by this script if they point to this repository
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
        --gui)
            INSTALL_GUI=1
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

# Normalize trailing slashes (keep "/" intact)
if [[ "$PREFIX" != "/" ]]; then
    PREFIX="${PREFIX%/}"
fi
if [[ "$APPLICATIONS_DIR" != "/" ]]; then
    APPLICATIONS_DIR="${APPLICATIONS_DIR%/}"
fi

TARGET_BIN="${PREFIX}/c989mctl"
TARGET_GUI_BIN="${PREFIX}/c989m-gui"
TARGET_DESKTOP="${APPLICATIONS_DIR}/c989m.desktop"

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

ensure_dir() {
    local dir="$1"
    if [[ ! -d "$dir" ]]; then
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Would create directory: ${dir}"
        else
            mkdir -p "$dir"
        fi
    fi
}

install_symlink() {
    local source_path="$1"
    local target_path="$2"

    if [[ -L "$target_path" ]]; then
        if is_same_target "$target_path" "$source_path"; then
            if [[ "$DRY_RUN" -eq 1 ]]; then
                echo "[dry-run] Symlink already up to date: ${target_path} -> ${source_path}"
            else
                echo "Symlink already up to date: ${target_path} -> ${source_path}"
            fi
        else
            if [[ "$DRY_RUN" -eq 1 ]]; then
                echo "[dry-run] Would update symlink: ${target_path} -> ${source_path} (currently $(readlink "$target_path"))"
            else
                ln -sfn "$source_path" "$target_path"
                echo "Updated symlink: ${target_path} -> ${source_path}"
            fi
        fi
    elif [[ -e "$target_path" ]]; then
        echo "Error: ${target_path} already exists and is not a symlink; refusing to overwrite." >&2
        return 1
    else
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Would create symlink: ${target_path} -> ${source_path}"
        else
            ln -s "$source_path" "$target_path"
            echo "Installed symlink: ${target_path} -> ${source_path}"
        fi
    fi
}

uninstall_symlink() {
    local target_path="$1"
    local expected_source="$2"

    if [[ ! -e "$target_path" && ! -L "$target_path" ]]; then
        echo "Nothing to uninstall: ${target_path} does not exist."
        return 0
    fi
    if [[ ! -L "$target_path" ]]; then
        echo "Error: refusing to remove non-symlink file ${target_path}" >&2
        return 1
    fi
    if ! is_same_target "$target_path" "$expected_source"; then
        echo "Error: refusing to remove ${target_path} (points to '$(readlink "$target_path")', not '${expected_source}')" >&2
        return 1
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] Would remove symlink: ${target_path} -> ${expected_source}"
    else
        rm "$target_path"
        echo "Removed symlink: ${target_path}"
    fi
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
    uninstall_symlink "$TARGET_BIN" "$SOURCE_BIN"
    if [[ "$INSTALL_GUI" -eq 1 ]]; then
        uninstall_symlink "$TARGET_GUI_BIN" "$SOURCE_GUI_BIN"
        uninstall_symlink "$TARGET_DESKTOP" "$SOURCE_DESKTOP"
    fi
    exit 0
fi

# Pre-flight validation before creating any symlinks
if [[ ! -x "$SOURCE_BIN" ]]; then
    echo "Error: ${SOURCE_BIN} is not executable" >&2
    exit 1
fi

if [[ "$INSTALL_GUI" -eq 1 ]]; then
    if [[ ! -f "$SOURCE_DESKTOP" ]]; then
        echo "Error: desktop entry not found at ${SOURCE_DESKTOP}" >&2
        exit 1
    fi
    if [[ ! -x "$SOURCE_GUI_BIN" ]]; then
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Note: GUI release binary not found at ${SOURCE_GUI_BIN}"
            echo "          Build it first with: cd \"${REPO_ROOT}/rust\" && cargo build --release -p c989m-gui"
        else
            echo "Error: GUI release binary not found or not executable at ${SOURCE_GUI_BIN}" >&2
            echo "Build it first with:" >&2
            echo "  cd \"${REPO_ROOT}/rust\" && cargo build --release -p c989m-gui" >&2
            exit 1
        fi
    fi
    # Refuse to clobber regular files before mutating anything
    if [[ -e "$TARGET_GUI_BIN" && ! -L "$TARGET_GUI_BIN" ]]; then
        echo "Error: ${TARGET_GUI_BIN} already exists and is not a symlink; refusing to overwrite." >&2
        exit 1
    fi
    if [[ -e "$TARGET_DESKTOP" && ! -L "$TARGET_DESKTOP" ]]; then
        echo "Error: ${TARGET_DESKTOP} already exists and is not a symlink; refusing to overwrite." >&2
        exit 1
    fi
fi

if [[ -e "$TARGET_BIN" && ! -L "$TARGET_BIN" ]]; then
    echo "Error: ${TARGET_BIN} already exists and is not a symlink; refusing to overwrite." >&2
    exit 1
fi

# Install flow
ensure_dir "$PREFIX"
install_symlink "$SOURCE_BIN" "$TARGET_BIN"

if [[ "$INSTALL_GUI" -eq 1 ]]; then
    install_symlink "$SOURCE_GUI_BIN" "$TARGET_GUI_BIN"
    ensure_dir "$APPLICATIONS_DIR"
    install_symlink "$SOURCE_DESKTOP" "$TARGET_DESKTOP"
fi

check_path "$PREFIX"
run_diagnostics
