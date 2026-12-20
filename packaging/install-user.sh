#!/usr/bin/env bash
# Non-root user installer for c989mctl (and optionally c989m-gui) for the Cloud Nine C989M keyboard.
# Creates/removes symlinks in user directories, writes a managed desktop launcher, and runs read-only OS checks.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd -P)"
SOURCE_BIN="${REPO_ROOT}/c989mctl"
SOURCE_GUI_BIN="${C989M_GUI_BIN:-${REPO_ROOT}/rust/target/release/c989m-gui}"
SOURCE_DESKTOP="${REPO_ROOT}/rust/assets/c989m.desktop"
DESKTOP_MARKER="# Managed by c989m-linux packaging/install-user.sh"

PREFIX=""
APPLICATIONS_DIR=""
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
  --uninstall    Remove symlinks and managed desktop entry installed by this script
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

if [[ -z "$PREFIX" ]]; then
    if [[ -n "${XDG_BIN_HOME:-}" ]]; then
        PREFIX="$XDG_BIN_HOME"
    elif [[ -n "${HOME:-}" ]]; then
        PREFIX="${HOME}/.local/bin"
    else
        echo "Error: HOME is unset; specify --prefix DIR or set XDG_BIN_HOME" >&2
        exit 1
    fi
fi

if [[ "$INSTALL_GUI" -eq 1 ]]; then
    if [[ -n "${XDG_DATA_HOME:-}" ]]; then
        APPLICATIONS_DIR="${XDG_DATA_HOME}/applications"
    elif [[ -n "${HOME:-}" ]]; then
        APPLICATIONS_DIR="${HOME}/.local/share/applications"
    else
        echo "Error: HOME is unset; set HOME or XDG_DATA_HOME when using --gui" >&2
        exit 1
    fi

    if [[ -e "$SOURCE_GUI_BIN" ]]; then
        SOURCE_GUI_BIN="$(readlink -f "$SOURCE_GUI_BIN")"
    elif [[ "$SOURCE_GUI_BIN" != /* ]]; then
        _resolved_gui="$(readlink -m "$SOURCE_GUI_BIN" 2>/dev/null || true)"
        if [[ -n "$_resolved_gui" ]]; then
            SOURCE_GUI_BIN="$_resolved_gui"
        else
            SOURCE_GUI_BIN="$(pwd -P)/${SOURCE_GUI_BIN}"
        fi
    fi
fi

# Normalize trailing slashes (keep "/" intact)
if [[ "$PREFIX" != "/" ]]; then
    PREFIX="${PREFIX%/}"
fi
if [[ -n "$APPLICATIONS_DIR" && "$APPLICATIONS_DIR" != "/" ]]; then
    APPLICATIONS_DIR="${APPLICATIONS_DIR%/}"
fi

resolve_abs_path() {
    local p="$1"
    if [[ "$p" == /* ]]; then
        printf '%s' "$p"
    else
        local resolved
        resolved="$(readlink -m "$p" 2>/dev/null || true)"
        if [[ -n "$resolved" ]]; then
            printf '%s' "$resolved"
        else
            printf '%s/%s' "$(pwd -P)" "$p"
        fi
    fi
}

TARGET_BIN="${PREFIX}/c989mctl"
TARGET_GUI_BIN="${PREFIX}/c989m-gui"
TARGET_GUI_BIN_ABS="$(resolve_abs_path "$TARGET_GUI_BIN")"
TARGET_DESKTOP="${APPLICATIONS_DIR:+${APPLICATIONS_DIR}/c989m.desktop}"

if [[ ! -f "$SOURCE_BIN" ]]; then
    echo "Error: expected CLI entrypoint not found at ${SOURCE_BIN}" >&2
    exit 1
fi

is_same_target() {
    local link_path="$1"
    local expected="$2"
    local raw_target resolved_target resolved_expected
    raw_target="$(readlink "$link_path" 2>/dev/null || true)"
    if [[ "$raw_target" == "$expected" ]]; then
        return 0
    fi
    resolved_target="$(readlink -f "$link_path" 2>/dev/null || true)"
    resolved_expected="$(readlink -f "$expected" 2>/dev/null || true)"
    if [[ -n "$resolved_target" && "$resolved_target" == "$expected" ]]; then
        return 0
    fi
    if [[ -n "$resolved_target" && -n "$resolved_expected" && "$resolved_target" == "$resolved_expected" ]]; then
        return 0
    fi
    return 1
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

format_desktop_exec() {
    local bin_path="$1"
    local escaped="${bin_path//%/%%}"
    local reserved_re='[[:space:]"'"'"'\\><~|&;$*?()#`]'
    if [[ "$escaped" =~ $reserved_re ]]; then
        escaped="${escaped//\\/\\\\\\\\}"
        escaped="${escaped//\"/\\\\\"}"
        escaped="${escaped//\`/\\\\\`}"
        escaped="${escaped//\$/\\\\\$}"
        printf '"%s"' "$escaped"
    else
        printf '%s' "$escaped"
    fi
}

render_desktop_body() {
    local exec_val
    exec_val="$(format_desktop_exec "$TARGET_GUI_BIN_ABS")"
    local line found_exec=0
    while IFS= read -r line || [[ -n "$line" ]]; do
        if [[ "$line" == "Exec=c989m-gui" ]]; then
            printf 'Exec=%s\n' "$exec_val"
            found_exec=1
        else
            printf '%s\n' "$line"
        fi
    done < "$SOURCE_DESKTOP"
    if [[ "$found_exec" -ne 1 ]]; then
        echo "Error: expected 'Exec=c989m-gui' line in ${SOURCE_DESKTOP}" >&2
        return 1
    fi
}

render_desktop_entry() {
    local body_checksum
    body_checksum="$(render_desktop_body | sha256sum)"
    body_checksum="${body_checksum%% *}"
    printf '%s\n' "$DESKTOP_MARKER"
    printf '# Source: %s\n' "$SOURCE_DESKTOP"
    printf '# Checksum: %s\n' "$body_checksum"
    render_desktop_body
}

is_managed_desktop_file() {
    local target_path="$1"
    local expected_source="$2"
    [[ -f "$target_path" && ! -L "$target_path" ]] || return 1

    local line1="" line2="" line3=""
    {
        IFS= read -r line1 || return 1
        IFS= read -r line2 || return 1
        IFS= read -r line3 || return 1
    } < "$target_path"

    [[ "$line1" == "$DESKTOP_MARKER" ]] || return 1
    [[ "$line2" == "# Source: "* ]] || return 1
    [[ "$line3" == "# Checksum: "* ]] || return 1

    local recorded_source="${line2#\# Source: }"
    if [[ "$recorded_source" != "$expected_source" ]]; then
        local resolved_recorded resolved_expected
        resolved_recorded="$(readlink -f "$recorded_source" 2>/dev/null || true)"
        resolved_expected="$(readlink -f "$expected_source" 2>/dev/null || true)"
        if [[ -z "$resolved_recorded" || -z "$resolved_expected" || "$resolved_recorded" != "$resolved_expected" ]]; then
            return 1
        fi
    fi

    local recorded_checksum="${line3#\# Checksum: }"
    [[ "$recorded_checksum" =~ ^[0-9a-f]{64}$ ]] || return 1

    local actual_checksum
    actual_checksum="$(tail -n +4 "$target_path" | sha256sum)"
    actual_checksum="${actual_checksum%% *}"
    [[ "$actual_checksum" == "$recorded_checksum" ]]
}

write_desktop_atomically() {
    local target_path="$1"
    local parent_dir
    parent_dir="$(dirname "$target_path")"
    local tmp_file
    tmp_file="$(mktemp "${parent_dir}/.c989m.desktop.XXXXXX")"
    if ! render_desktop_entry > "$tmp_file"; then
        rm -f "$tmp_file"
        return 1
    fi
    chmod 0644 "$tmp_file"
    mv -f "$tmp_file" "$target_path"
}

install_desktop() {
    local target_path="$1"
    local exec_val desired_checksum current_checksum
    exec_val="$(format_desktop_exec "$TARGET_GUI_BIN_ABS")"
    desired_checksum="$(render_desktop_entry | sha256sum)"
    desired_checksum="${desired_checksum%% *}"

    if [[ -L "$target_path" ]]; then
        if ! is_same_target "$target_path" "$SOURCE_DESKTOP"; then
            echo "Error: ${target_path} is a symlink pointing to '$(readlink "$target_path")', not '${SOURCE_DESKTOP}'; refusing to overwrite." >&2
            return 1
        fi
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Would replace legacy symlink with desktop entry: ${target_path} (Exec=${exec_val})"
        else
            write_desktop_atomically "$target_path"
            echo "Replaced legacy symlink with desktop entry: ${target_path} (Exec=${exec_val})"
        fi
    elif [[ -e "$target_path" ]]; then
        if ! is_managed_desktop_file "$target_path" "$SOURCE_DESKTOP"; then
            echo "Error: ${target_path} already exists and is not managed by this installer (or was locally modified); refusing to overwrite." >&2
            return 1
        fi
        current_checksum="$(sha256sum < "$target_path")"
        current_checksum="${current_checksum%% *}"
        if [[ "$current_checksum" == "$desired_checksum" ]]; then
            if [[ "$DRY_RUN" -eq 1 ]]; then
                echo "[dry-run] Desktop entry already up to date: ${target_path}"
            else
                echo "Desktop entry already up to date: ${target_path}"
            fi
        else
            if [[ "$DRY_RUN" -eq 1 ]]; then
                echo "[dry-run] Would update desktop entry: ${target_path} (Exec=${exec_val})"
            else
                write_desktop_atomically "$target_path"
                echo "Updated desktop entry: ${target_path} (Exec=${exec_val})"
            fi
        fi
    else
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "[dry-run] Would write desktop entry: ${target_path} (Exec=${exec_val})"
        else
            write_desktop_atomically "$target_path"
            echo "Installed desktop entry: ${target_path} (Exec=${exec_val})"
        fi
    fi
}

uninstall_desktop() {
    local target_path="$1"
    local expected_source="$2"

    if [[ ! -e "$target_path" && ! -L "$target_path" ]]; then
        echo "Nothing to uninstall: ${target_path} does not exist."
        return 0
    fi
    if [[ -L "$target_path" ]]; then
        uninstall_symlink "$target_path" "$expected_source"
        return $?
    fi
    if ! is_managed_desktop_file "$target_path" "$expected_source"; then
        echo "Error: refusing to remove unmanaged or locally modified file ${target_path}" >&2
        return 1
    fi
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] Would remove desktop entry: ${target_path}"
    else
        rm "$target_path"
        echo "Removed desktop entry: ${target_path}"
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

udev_rule_lacks_7040() {
    local rule_file="$1"
    local line stripped has_8006=0 has_7040=0
    while IFS= read -r line || [[ -n "$line" ]]; do
        stripped="${line#"${line%%[![:space:]]*}"}"
        [[ -z "$stripped" || "$stripped" == \#* ]] && continue
        if [[ "${stripped,,}" == *8006* ]]; then
            has_8006=1
        fi
        if [[ "${stripped,,}" == *7040* ]]; then
            has_7040=1
        fi
    done < "$rule_file"
    [[ "$has_8006" -eq 1 && "$has_7040" -eq 0 ]]
}

run_diagnostics() {
    echo ""
    echo "OS integration diagnostics (read-only):"

    # 1. Check udev rule for non-root hidraw access (runtime 0c45:8006 + BootROM 0c45:7040)
    local udev_etc="${C989M_UDEV_ETC_DIR:-/etc/udev/rules.d}/70-c989m.rules"
    local udev_lib="${C989M_UDEV_LIB_DIR:-/usr/lib/udev/rules.d}/70-c989m.rules"
    local udev_active=""
    if [[ -f "$udev_etc" ]]; then
        udev_active="$udev_etc"
    elif [[ -f "$udev_lib" ]]; then
        udev_active="$udev_lib"
    fi

    if [[ -n "$udev_active" ]]; then
        if udev_rule_lacks_7040 "$udev_active"; then
            echo "[warn] udev rule lacks 0c45:7040 BootROM ISP recovery coverage: ${udev_active}"
            echo "       To update for dual-PID (0c45:8006 + 0c45:7040) non-root access, run manually:"
            echo "         sudo install -Dm644 \"${REPO_ROOT}/udev/70-c989m.rules\" /etc/udev/rules.d/70-c989m.rules"
            echo "         sudo udevadm control --reload-rules"
            echo "         sudo udevadm trigger --subsystem-match=hidraw"
        else
            echo "[ok] udev rule installed: ${udev_active}"
        fi
    else
        echo "[missing] udev rule 70-c989m.rules not found in /etc/udev/rules.d or /usr/lib/udev/rules.d"
        echo "          To enable non-root hidraw access (0c45:8006 + 0c45:7040), run manually:"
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
        uninstall_desktop "$TARGET_DESKTOP" "$SOURCE_DESKTOP"
    fi
    exit 0
fi

# Pre-flight validation before creating any symlinks or files
if [[ ! -x "$SOURCE_BIN" ]]; then
    echo "Error: ${SOURCE_BIN} is not executable" >&2
    exit 1
fi

if [[ "$INSTALL_GUI" -eq 1 ]]; then
    if [[ ! -f "$SOURCE_DESKTOP" ]]; then
        echo "Error: desktop entry not found at ${SOURCE_DESKTOP}" >&2
        exit 1
    fi
    if ! render_desktop_body >/dev/null; then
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
    # Refuse to clobber unmanaged files before mutating anything
    if [[ -e "$TARGET_GUI_BIN" && ! -L "$TARGET_GUI_BIN" ]]; then
        echo "Error: ${TARGET_GUI_BIN} already exists and is not a symlink; refusing to overwrite." >&2
        exit 1
    fi
    if [[ -L "$TARGET_DESKTOP" ]]; then
        if ! is_same_target "$TARGET_DESKTOP" "$SOURCE_DESKTOP"; then
            echo "Error: ${TARGET_DESKTOP} is a symlink pointing to '$(readlink "$TARGET_DESKTOP")', not '${SOURCE_DESKTOP}'; refusing to overwrite." >&2
            exit 1
        fi
    elif [[ -e "$TARGET_DESKTOP" ]]; then
        if ! is_managed_desktop_file "$TARGET_DESKTOP" "$SOURCE_DESKTOP"; then
            echo "Error: ${TARGET_DESKTOP} already exists and is not managed by this installer (or was locally modified); refusing to overwrite." >&2
            exit 1
        fi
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
    install_desktop "$TARGET_DESKTOP"
fi

check_path "$PREFIX"
run_diagnostics
