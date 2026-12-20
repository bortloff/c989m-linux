//! Read-only host environment diagnostics (Linux USB, `udev` `hidraw`, and `HID-BPF` checks).
//!
//! Detects the runtime keyboard (`0c45:8006`) and the cold-boot SONiX `SN32F248B` Mask-ROM ISP
//! recovery device (`0c45:7040`), probes non-root `O_RDWR` access to the active `if00`
//! `/dev/hidraw*` node, and inspects the installed `70-c989m.rules` for dual-PID coverage.
//! Never writes bytes, issues ioctls, or invokes `sudo`.

/// Status level for an individual host environment diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckStatus {
    /// Check passed cleanly.
    Ok,
    /// Optional feature or non-blocking issue detected (e.g. missing F13-F24 HID-BPF fixup).
    Warning,
    /// Blocking issue preventing live hardware communication (e.g. unplugged or permission denied).
    Error,
    /// Check does not apply on this operating system or in the current USB mode.
    NotApplicable,
}

/// Structured result for a single diagnostic card in the Setup Guide modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticCheck {
    /// Stable machine identifier (`"usb"`, `"hidraw"`, `"hid_bpf"`).
    pub id: &'static str,
    /// Short card title.
    pub title: String,
    /// Severity / pass state.
    pub status: CheckStatus,
    /// Plain-English one-line summary.
    pub summary: String,
    /// Optional expanded explanation.
    pub detail: Option<String>,
    /// Optional copyable shell command to resolve the issue (never executed automatically).
    pub fix_command: Option<String>,
}

/// USB enumeration mode for the Cloud Nine C989M (`0c45:8006` runtime vs `0c45:7040` BootROM).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UsbPresence {
    /// Normal runtime keyboard enumerated (`0c45:8006`).
    Runtime8006,
    /// Cold-boot SONiX Mask-ROM ISP recovery device enumerated (`0c45:7040`).
    BootRom7040,
    /// Neither runtime nor BootROM PID detected on USB/HID.
    Missing,
}

/// Aggregated read-only environment diagnostics for the Cloud Nine C989M.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDiagnostics {
    /// Active USB enumeration mode (`Runtime8006`, `BootRom7040`, or `Missing`).
    pub usb_mode: UsbPresence,
    /// USB device (`0c45:8006` / `0c45:7040`) enumeration status.
    pub usb_present: CheckStatus,
    /// Non-root `O_RDWR` access to `if00` `/dev/hidraw*` (+ dual-PID `udev` rule coverage).
    pub hidraw_access: CheckStatus,
    /// `udev-hid-bpf` descriptor patch status (`byte[60] == 0xff` vs stock `0x65`).
    pub hid_bpf_patch: CheckStatus,
    /// Resolved `/dev/hidrawX` node for `if00`, if present.
    pub hidraw_path: Option<String>,
    /// Ordered list of diagnostic cards for UI presentation.
    pub checks: Vec<DiagnosticCheck>,
}

impl HostDiagnostics {
    /// Returns `true` when USB, `hidraw`, and `HID-BPF` are all healthy (or N/A).
    pub fn is_ready(&self) -> bool {
        self.usb_present == CheckStatus::Ok
            && matches!(
                self.hidraw_access,
                CheckStatus::Ok | CheckStatus::NotApplicable
            )
            && matches!(
                self.hid_bpf_patch,
                CheckStatus::Ok | CheckStatus::NotApplicable
            )
    }

    /// Returns `true` if any diagnostic check needs user attention.
    pub fn needs_setup(&self) -> bool {
        !self.is_ready()
    }

    /// Returns `true` when the Linux HID-BPF F13-F24 descriptor fixup is missing.
    pub fn bpf_missing(&self) -> bool {
        self.hid_bpf_patch == CheckStatus::Warning
    }
}

/// Canonical install path of the non-root `udev` rule written by [`UDEV_FIX_CMD`].
pub const UDEV_RULES_PATH: &str = "/etc/udev/rules.d/70-c989m.rules";

/// `70-c989m.rules` locations in `udev` precedence order (`/etc` overrides `/run` overrides
/// `/usr/lib`); the first existing file is the effective rule set.
pub const UDEV_RULE_SEARCH_PATHS: [&str; 3] = [
    UDEV_RULES_PATH,
    "/run/udev/rules.d/70-c989m.rules",
    "/usr/lib/udev/rules.d/70-c989m.rules",
];

/// The 3 rule lines of `udev/70-c989m.rules`: tag runtime `0c45:8006` and BootROM `0c45:7040`,
/// then grant `uaccess` on interface `if00` only.
pub const UDEV_RULE_LINES: [&str; 3] = [
    r#"SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="8006", ENV{C989M_HIDRAW}="1""#,
    r#"SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="7040", ENV{C989M_HIDRAW}="1""#,
    r#"SUBSYSTEM=="hidraw", ENV{C989M_HIDRAW}=="1", ATTRS{bInterfaceNumber}=="00", TAG+="uaccess""#,
];

/// Copy-only shell command that installs all 3 [`UDEV_RULE_LINES`] and reloads `udev`.
pub const UDEV_FIX_CMD: &str = r#"printf '%s\n' 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="8006", ENV{C989M_HIDRAW}="1"' 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="7040", ENV{C989M_HIDRAW}="1"' 'SUBSYSTEM=="hidraw", ENV{C989M_HIDRAW}=="1", ATTRS{bInterfaceNumber}=="00", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-c989m.rules >/dev/null && sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw"#;

/// Which C989M devices an installed `70-c989m.rules` file covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct UdevRuleCoverage {
    /// A rule matches runtime `0c45:8006`.
    pub runtime_8006: bool,
    /// A rule matches cold-boot Mask-ROM ISP `0c45:7040`.
    pub bootrom_7040: bool,
    /// A rule grants `TAG+="uaccess"`.
    pub uaccess: bool,
}

impl UdevRuleCoverage {
    /// Parse `udev` rules text (comments ignored; whitespace- and case-insensitive).
    pub fn parse(text: &str) -> Self {
        let mut cov = Self::default();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let compact: String = trimmed
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            let sonix = compact.contains(r#"{idvendor}=="0c45""#);
            cov.runtime_8006 |= sonix && compact.contains(r#"{idproduct}=="8006""#);
            cov.bootrom_7040 |= sonix && compact.contains(r#"{idproduct}=="7040""#);
            cov.uaccess |= compact.contains(r#"tag+="uaccess""#);
        }
        cov
    }

    /// `true` when runtime, BootROM, and `uaccess` are all covered (current `v1.1` rule).
    pub const fn is_complete(self) -> bool {
        self.runtime_8006 && self.bootrom_7040 && self.uaccess
    }

    /// `true` for an outdated `v1.0` rule that covers `0c45:8006` but not BootROM `0c45:7040`.
    pub const fn lacks_bootrom(self) -> bool {
        self.runtime_8006 && !self.bootrom_7040
    }
}

/// Run read-only host environment checks without modifying system state or invoking `sudo`.
pub fn run_diagnostics() -> HostDiagnostics {
    #[cfg(target_os = "linux")]
    {
        linux::run_linux_diagnostics()
    }

    #[cfg(not(target_os = "linux"))]
    {
        non_linux::run_non_linux_diagnostics()
    }
}

const USB_CARD_TITLE: &str = "USB Device (0c45:8006 / 0c45:7040)";
const BOOTROM_SUMMARY: &str = "Keyboard detected in SONiX Mask-ROM ISP Recovery Mode (0c45:7040) — open System → Firmware Update & Recovery";
const BOOTROM_DETAIL: &str = "The SN32F248B is running its BootROM instead of the keyboard firmware (e.g. after an interrupted flash). Runtime keymap/lighting reads and writes are unavailable until firmware is re-flashed.";

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{
        BOOTROM_DETAIL, BOOTROM_SUMMARY, CheckStatus, DiagnosticCheck, HostDiagnostics,
        UDEV_FIX_CMD, UDEV_RULE_SEARCH_PATHS, USB_CARD_TITLE, UdevRuleCoverage, UsbPresence,
    };

    const BPF_FIX_CMD: &str = "BPF_DIR=$([ -d bpf ] && echo bpf || echo /usr/share/c989m-linux/bpf) && bpftool btf dump file /sys/kernel/btf/vmlinux format c > /tmp/vmlinux.h && clang -O2 -g -target bpf -I /tmp -I \"$BPF_DIR\" -c \"$BPF_DIR/0010-CloudNine__C989M.bpf.c\" -o /tmp/0010-CloudNine__C989M.bpf.o && sudo udev-hid-bpf install /tmp/0010-CloudNine__C989M.bpf.o";

    const HIDRAW_CARD_TITLE: &str = "Non-Root HID Access (udev)";
    const BPF_CARD_TITLE: &str = "F13–F24 Descriptor Patch (HID-BPF)";
    const PID_RUNTIME_HEX: &str = "8006";
    const PID_BOOTROM_HEX: &str = "7040";
    const IF00_RDESC_LEN: usize = 79;
    const RDESC_PATCHED: [u8; 3] = [0x2A, 0xFF, 0x00];
    const RDESC_STOCK: [u8; 3] = [0x2A, 0x65, 0x00];

    /// Effective installed `70-c989m.rules` state (first existing path in `udev` precedence order).
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum UdevRuleState {
        NotInstalled,
        Unreadable,
        Installed(PathBuf, UdevRuleCoverage),
    }

    impl UdevRuleState {
        fn outdated_path(&self) -> Option<&Path> {
            match self {
                Self::Installed(path, cov) if cov.lacks_bootrom() => Some(path),
                Self::Installed(..) | Self::NotInstalled | Self::Unreadable => None,
            }
        }
    }

    pub fn run_linux_diagnostics() -> HostDiagnostics {
        let rule_paths = UDEV_RULE_SEARCH_PATHS.map(Path::new);
        run_linux_diagnostics_at(
            Path::new("/sys"),
            Path::new("/dev"),
            &rule_paths,
            |dev_path| {
                // Read-only permission check: opens O_RDWR without writing bytes or issuing ioctls.
                OpenOptions::new().read(true).write(true).open(dev_path)?;
                Ok(())
            },
        )
    }

    fn inspect_udev_rules(rule_paths: &[&Path]) -> UdevRuleState {
        let Some(path) = rule_paths.iter().find(|p| p.is_file()) else {
            return UdevRuleState::NotInstalled;
        };
        fs::read_to_string(path).map_or_else(
            |_| UdevRuleState::Unreadable,
            |text| UdevRuleState::Installed(path.to_path_buf(), UdevRuleCoverage::parse(&text)),
        )
    }

    fn is_hid_dir_name_for(name: &str, pid_hex: &str) -> bool {
        name.to_ascii_lowercase()
            .contains(&format!(":0c45:{pid_hex}."))
    }

    fn uevent_matches(uevent_path: &Path, pid_hex: &str) -> bool {
        fs::read_to_string(uevent_path).is_ok_and(|content| {
            let low = content.to_ascii_lowercase();
            low.contains(&format!("00000c45:0000{pid_hex}"))
                || low.contains(&format!("0c45:{pid_hex}"))
        })
    }

    fn find_hid_devices(sysfs_root: &Path, pid_hex: &str) -> Vec<PathBuf> {
        let hid_root = sysfs_root.join("bus").join("hid").join("devices");
        let Ok(entries) = fs::read_dir(&hid_root) else {
            return Vec::new();
        };

        let mut matches: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|n| is_hid_dir_name_for(n, pid_hex))
                    || uevent_matches(&entry.path().join("uevent"), pid_hex)
            })
            .map(|entry| entry.path())
            .collect();
        matches.sort();
        matches
    }

    /// Runtime `0c45:8006` wins over BootROM `0c45:7040` if both are somehow enumerated.
    fn detect_usb(sysfs_root: &Path) -> (UsbPresence, Vec<PathBuf>) {
        let runtime = find_hid_devices(sysfs_root, PID_RUNTIME_HEX);
        if !runtime.is_empty() {
            return (UsbPresence::Runtime8006, runtime);
        }
        let bootrom = find_hid_devices(sysfs_root, PID_BOOTROM_HEX);
        if !bootrom.is_empty() {
            return (UsbPresence::BootRom7040, bootrom);
        }
        (UsbPresence::Missing, Vec::new())
    }

    const fn pid_hex_for(mode: UsbPresence) -> &'static str {
        match mode {
            UsbPresence::Runtime8006 | UsbPresence::Missing => PID_RUNTIME_HEX,
            UsbPresence::BootRom7040 => PID_BOOTROM_HEX,
        }
    }

    fn is_interface_00(device_dir: &Path, mode: UsbPresence) -> bool {
        // Check parent USB interface's bInterfaceNumber (resolving symlinks when present).
        let parent_dir = fs::canonicalize(device_dir)
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| device_dir.parent().map(Path::to_path_buf));

        if let Some(parent) = parent_dir
            && let Ok(if_num) = fs::read_to_string(parent.join("bInterfaceNumber"))
        {
            return if_num.trim() == "00";
        }

        // Also try literal `device/../bInterfaceNumber`.
        if let Ok(if_num) = fs::read_to_string(device_dir.join("..").join("bInterfaceNumber")) {
            return if_num.trim() == "00";
        }

        match mode {
            // Runtime if00 has the unique 79-byte Boot/Vendor report descriptor (if01 is 268 bytes).
            UsbPresence::Runtime8006 | UsbPresence::Missing => {
                fs::read(device_dir.join("report_descriptor"))
                    .is_ok_and(|bytes| bytes.len() == IF00_RDESC_LEN)
            }
            // The Mask-ROM ISP device exposes a single vendor HID interface (if00).
            UsbPresence::BootRom7040 => true,
        }
    }

    fn find_if00_hidraw_name(
        sysfs_root: &Path,
        hid_devices: &[PathBuf],
        mode: UsbPresence,
    ) -> Option<String> {
        let pid_hex = pid_hex_for(mode);

        // Primary path: /sys/class/hidraw/hidraw*
        let hidraw_class = sysfs_root.join("class").join("hidraw");
        if let Ok(entries) = fs::read_dir(&hidraw_class) {
            let mut candidates: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            candidates.sort();

            for entry_path in candidates {
                let device_dir = entry_path.join("device");
                if !uevent_matches(&device_dir.join("uevent"), pid_hex)
                    || !is_interface_00(&device_dir, mode)
                {
                    continue;
                }
                if let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) {
                    return Some(name.to_owned());
                }
            }
        }

        // Secondary path: /sys/bus/hid/devices/*0C45:<pid>*/hidraw/hidraw*
        for hid_dev in hid_devices {
            if !is_interface_00(hid_dev, mode) {
                continue;
            }
            if let Ok(entries) = fs::read_dir(hid_dev.join("hidraw")) {
                let mut names: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| e.file_name().to_str().map(ToOwned::to_owned))
                    .collect();
                names.sort();
                if let Some(first) = names.into_iter().next() {
                    return Some(first);
                }
            }
        }

        None
    }

    fn inspect_if00_rdesc(hid_devices: &[PathBuf]) -> Option<Vec<u8>> {
        hid_devices.iter().find_map(|hid_dev| {
            fs::read(hid_dev.join("report_descriptor"))
                .ok()
                .filter(|bytes| bytes.len() == IF00_RDESC_LEN)
        })
    }

    fn check_usb(mode: UsbPresence, interface_count: usize) -> (CheckStatus, DiagnosticCheck) {
        let (status, summary, detail) = match mode {
            UsbPresence::Runtime8006 => (
                CheckStatus::Ok,
                "Cloud Nine C989M (0c45:8006) detected on USB HID".to_owned(),
                format!(
                    "Found {interface_count} runtime HID interface(s) under /sys/bus/hid/devices."
                ),
            ),
            UsbPresence::BootRom7040 => (
                CheckStatus::Warning,
                BOOTROM_SUMMARY.to_owned(),
                BOOTROM_DETAIL.to_owned(),
            ),
            UsbPresence::Missing => (
                CheckStatus::Error,
                "Cloud Nine C989M (0c45:8006 / 0c45:7040) not detected".to_owned(),
                "Connect the keyboard over USB and click Re-check, or explore in Demo Mode."
                    .to_owned(),
            ),
        };
        (
            status,
            DiagnosticCheck {
                id: "usb",
                title: USB_CARD_TITLE.to_owned(),
                status,
                summary,
                detail: Some(detail),
                fix_command: None,
            },
        )
    }

    fn hidraw_card(
        status: CheckStatus,
        summary: String,
        detail: Option<String>,
        with_fix: bool,
    ) -> DiagnosticCheck {
        DiagnosticCheck {
            id: "hidraw",
            title: HIDRAW_CARD_TITLE.to_owned(),
            status,
            summary,
            detail,
            fix_command: with_fix.then(|| UDEV_FIX_CMD.to_owned()),
        }
    }

    fn outdated_rule_note(rule_path: &Path) -> String {
        format!(
            "Installed {} is an older v1.0 rule covering runtime 0c45:8006 only; it lacks the SONiX Mask-ROM ISP recovery PID 0c45:7040, so firmware recovery would fail with permission denied. Re-install the dual-PID (8006 + 7040) rule below.",
            rule_path.display()
        )
    }

    fn check_hidraw<F>(
        mode: UsbPresence,
        sysfs_root: &Path,
        dev_root: &Path,
        hid_devices: &[PathBuf],
        rules: &UdevRuleState,
        probe_open: F,
    ) -> (CheckStatus, Option<String>, DiagnosticCheck)
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        let outdated = rules.outdated_path();

        if mode == UsbPresence::Missing {
            return (
                CheckStatus::Error,
                None,
                hidraw_card(
                    CheckStatus::Error,
                    "Waiting for USB keyboard before checking /dev/hidraw* permissions".to_owned(),
                    outdated.map(outdated_rule_note),
                    true,
                ),
            );
        }

        let Some(node_name) = find_if00_hidraw_name(sysfs_root, hid_devices, mode) else {
            return (
                CheckStatus::Error,
                None,
                hidraw_card(
                    CheckStatus::Error,
                    "C989M configuration interface if00 (/dev/hidraw*) not found".to_owned(),
                    Some(
                        "Ensure the hidraw kernel module is loaded and udev/70-c989m.rules is installed."
                            .to_owned(),
                    ),
                    true,
                ),
            );
        };

        let full_path = dev_root.join(&node_name);
        let display_path = full_path.display().to_string();
        let pid_label = match mode {
            UsbPresence::BootRom7040 => "BootROM 0c45:7040",
            UsbPresence::Runtime8006 | UsbPresence::Missing => "runtime 0c45:8006",
        };

        let (status, summary, detail, with_fix) = match probe_open(&full_path) {
            Ok(()) => outdated.map_or_else(
                || {
                    (
                        CheckStatus::Ok,
                        format!("Non-root read/write access to {display_path} is enabled"),
                        Some(format!(
                            "Configuration interface if00 ({pid_label}) opened cleanly with O_RDWR (uaccess ACL active)."
                        )),
                        false,
                    )
                },
                |rule_path| {
                    (
                        CheckStatus::Warning,
                        format!(
                            "{display_path} is accessible, but the installed udev rule lacks BootROM 0c45:7040 recovery coverage"
                        ),
                        Some(outdated_rule_note(rule_path)),
                        true,
                    )
                },
            ),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                let (summary, detail) = match (mode, outdated) {
                    (UsbPresence::BootRom7040, Some(rule_path)) => (
                        format!(
                            "Permission denied opening {display_path} (installed udev rule covers 0c45:8006 only, not BootROM 0c45:7040)"
                        ),
                        outdated_rule_note(rule_path),
                    ),
                    _ => (
                        format!("Permission denied opening {display_path} (missing udev rule)"),
                        format!(
                            "Install udev/70-c989m.rules so systemd-logind grants a uaccess ACL on if00 ({pid_label}) without sudo."
                        ),
                    ),
                };
                (CheckStatus::Error, summary, Some(detail), true)
            }
            Err(err) => (
                CheckStatus::Error,
                format!("Unable to open {display_path}: {err}"),
                Some(
                    "Verify udev/70-c989m.rules is installed and replug the keyboard if needed."
                        .to_owned(),
                ),
                true,
            ),
        };

        (
            status,
            Some(display_path),
            hidraw_card(status, summary, detail, with_fix),
        )
    }

    fn bpf_card(
        status: CheckStatus,
        summary: String,
        detail: Option<String>,
        with_fix: bool,
    ) -> (CheckStatus, DiagnosticCheck) {
        (
            status,
            DiagnosticCheck {
                id: "hid_bpf",
                title: BPF_CARD_TITLE.to_owned(),
                status,
                summary,
                detail,
                fix_command: with_fix.then(|| BPF_FIX_CMD.to_owned()),
            },
        )
    }

    fn check_hid_bpf(mode: UsbPresence, hid_devices: &[PathBuf]) -> (CheckStatus, DiagnosticCheck) {
        match mode {
            UsbPresence::Missing => {
                return bpf_card(
                    CheckStatus::NotApplicable,
                    "Connect C989M to inspect the 79-byte if00 HID report descriptor".to_owned(),
                    None,
                    false,
                );
            }
            UsbPresence::BootRom7040 => {
                return bpf_card(
                    CheckStatus::NotApplicable,
                    "Not applicable in SONiX Mask-ROM ISP Recovery Mode (0c45:7040)".to_owned(),
                    Some(
                        "The F13–F24 descriptor patch applies to the runtime keyboard (0c45:8006) after firmware is restored."
                            .to_owned(),
                    ),
                    false,
                );
            }
            UsbPresence::Runtime8006 => {}
        }

        let Some(desc) = inspect_if00_rdesc(hid_devices) else {
            return bpf_card(
                CheckStatus::Warning,
                "Unable to read 79-byte if00 report_descriptor from sysfs".to_owned(),
                Some("Cannot verify whether F13–F24 HID-BPF fixup is active.".to_owned()),
                true,
            );
        };

        let slice = [desc[59], desc[60], desc[61]];
        if slice == RDESC_PATCHED {
            bpf_card(
                CheckStatus::Ok,
                "F13–F24 HID-BPF descriptor patch active (Usage Max = 0xFF)".to_owned(),
                Some(
                    "79-byte if00 report_descriptor[59..62] == 2a ff 00; Linux hid-input passes F13–F24."
                        .to_owned(),
                ),
                false,
            )
        } else if slice == RDESC_STOCK {
            bpf_card(
                CheckStatus::Warning,
                "Stock HID descriptor caps keys at Usage 0x65 (F13–F24 dropped by Linux hid-input)"
                    .to_owned(),
                Some(
                    "79-byte if00 report_descriptor[59..62] == 2a 65 00. Requires clang, bpftool, libbpf, and udev-hid-bpf to compile and install the F13–F24 descriptor patch."
                        .to_owned(),
                ),
                true,
            )
        } else {
            bpf_card(
                CheckStatus::Warning,
                format!(
                    "Unexpected 79-byte if00 descriptor bytes at 59..62: {:02x} {:02x} {:02x}",
                    slice[0], slice[1], slice[2]
                ),
                Some("Expected 2a ff 00 (patched) or 2a 65 00 (stock).".to_owned()),
                true,
            )
        }
    }

    /// Run diagnostics against injectable sysfs/dev roots, `udev` rule paths, and open probe.
    pub fn run_linux_diagnostics_at<F>(
        sysfs_root: &Path,
        dev_root: &Path,
        udev_rule_paths: &[&Path],
        probe_open: F,
    ) -> HostDiagnostics
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        let (usb_mode, hid_devices) = detect_usb(sysfs_root);
        let rules = inspect_udev_rules(udev_rule_paths);
        let (usb_present, usb_check) = check_usb(usb_mode, hid_devices.len());
        let (hidraw_access, hidraw_path, hidraw_check) = check_hidraw(
            usb_mode,
            sysfs_root,
            dev_root,
            &hid_devices,
            &rules,
            probe_open,
        );
        let (hid_bpf_patch, bpf_check) = check_hid_bpf(usb_mode, &hid_devices);

        HostDiagnostics {
            usb_mode,
            usb_present,
            hidraw_access,
            hid_bpf_patch,
            hidraw_path,
            checks: vec![usb_check, hidraw_check, bpf_check],
        }
    }

    #[cfg(test)]
    mod tests {
        use std::sync::atomic::{AtomicU64, Ordering};

        use super::*;

        static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

        const V1_RULE_8006_ONLY: &str = "# C989M v1.0 rule (pre-firmware-update; mentions 7040 only in a comment)\nSUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"0c45\", ATTRS{idProduct}==\"8006\", ENV{C989M_HIDRAW}=\"1\"\nSUBSYSTEM==\"hidraw\", ENV{C989M_HIDRAW}==\"1\", ATTRS{bInterfaceNumber}==\"00\", TAG+=\"uaccess\"\n";
        const V11_RULE: &str = include_str!("../../../../udev/70-c989m.rules");

        fn temp_sysfs(tag: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "c989m-core-diag-{tag}-{}-{}",
                std::process::id(),
                TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn write_rule(root: &Path, name: &str, text: &str) -> PathBuf {
            let path = root.join("udev-rules").join(name).join("70-c989m.rules");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn make_rdesc_79(usage_max: u8) -> Vec<u8> {
            let mut desc = vec![0u8; IF00_RDESC_LEN];
            desc[59] = 0x2A;
            desc[60] = usage_max;
            desc[61] = 0x00;
            desc
        }

        fn setup_mock_c989m_sysfs(root: &Path, usage_max: u8) {
            // Physical USB interface dirs with bInterfaceNumber
            let if00_usb = root.join("devices/usb1/1-2:1.0");
            let if00_hid = if00_usb.join("0003:0C45:8006.0001");
            let if01_usb = root.join("devices/usb1/1-2:1.1");
            let if01_hid = if01_usb.join("0003:0C45:8006.0002");

            fs::create_dir_all(&if00_hid).unwrap();
            fs::create_dir_all(&if01_hid).unwrap();
            fs::write(if00_usb.join("bInterfaceNumber"), "00\n").unwrap();
            fs::write(if01_usb.join("bInterfaceNumber"), "01\n").unwrap();

            let uevent = "DRIVER=hid-generic\nHID_ID=0003:00000C45:00008006\n";
            fs::write(if00_hid.join("uevent"), uevent).unwrap();
            fs::write(if01_hid.join("uevent"), uevent).unwrap();
            fs::write(if00_hid.join("report_descriptor"), make_rdesc_79(usage_max)).unwrap();
            fs::write(if01_hid.join("report_descriptor"), vec![0u8; 268]).unwrap();

            // /sys/bus/hid/devices symlinks
            let bus_hid = root.join("bus/hid/devices");
            fs::create_dir_all(&bus_hid).unwrap();
            std::os::unix::fs::symlink(&if00_hid, bus_hid.join("0003:0C45:8006.0001")).unwrap();
            std::os::unix::fs::symlink(&if01_hid, bus_hid.join("0003:0C45:8006.0002")).unwrap();

            // /sys/class/hidraw/hidraw3 -> if00, hidraw4 -> if01
            let hr3 = root.join("class/hidraw/hidraw3");
            let hr4 = root.join("class/hidraw/hidraw4");
            fs::create_dir_all(&hr3).unwrap();
            fs::create_dir_all(&hr4).unwrap();
            std::os::unix::fs::symlink(&if00_hid, hr3.join("device")).unwrap();
            std::os::unix::fs::symlink(&if01_hid, hr4.join("device")).unwrap();
        }

        fn setup_mock_bootrom_sysfs(root: &Path) {
            // Mask-ROM ISP exposes a single vendor HID interface (if00) with a short descriptor.
            let if00_usb = root.join("devices/usb1/1-2:1.0");
            let if00_hid = if00_usb.join("0003:0C45:7040.0005");
            fs::create_dir_all(&if00_hid).unwrap();
            fs::write(if00_usb.join("bInterfaceNumber"), "00\n").unwrap();
            fs::write(
                if00_hid.join("uevent"),
                "DRIVER=hid-generic\nHID_ID=0003:00000C45:00007040\n",
            )
            .unwrap();
            fs::write(if00_hid.join("report_descriptor"), vec![0u8; 34]).unwrap();

            let bus_hid = root.join("bus/hid/devices");
            fs::create_dir_all(&bus_hid).unwrap();
            std::os::unix::fs::symlink(&if00_hid, bus_hid.join("0003:0C45:7040.0005")).unwrap();

            let hr5 = root.join("class/hidraw/hidraw5");
            fs::create_dir_all(&hr5).unwrap();
            std::os::unix::fs::symlink(&if00_hid, hr5.join("device")).unwrap();
        }

        fn eacces(_: &Path) -> io::Result<()> {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "permission denied",
            ))
        }

        fn card<'a>(diag: &'a HostDiagnostics, id: &str) -> &'a DiagnosticCheck {
            diag.checks.iter().find(|c| c.id == id).unwrap()
        }

        #[test]
        fn linux_diagnostics_unplugged_device() {
            let sys = temp_sysfs("unplugged");
            fs::create_dir_all(sys.join("bus/hid/devices")).unwrap();
            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[], |_| Ok(()));

            assert_eq!(diag.usb_mode, UsbPresence::Missing);
            assert_eq!(diag.usb_present, CheckStatus::Error);
            assert_eq!(diag.hidraw_access, CheckStatus::Error);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::NotApplicable);
            assert!(diag.hidraw_path.is_none());
            assert!(!diag.is_ready());
            assert!(diag.needs_setup());
            assert!(!diag.bpf_missing());
            assert_eq!(diag.checks.len(), 3);
            assert!(card(&diag, "usb").summary.contains("0c45:7040"));
            assert_eq!(
                card(&diag, "hidraw").fix_command.as_deref(),
                Some(UDEV_FIX_CMD)
            );

            // An outdated v1.0 rule is called out even while unplugged.
            let v1 = write_rule(&sys, "etc", V1_RULE_8006_ONLY);
            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[&v1], |_| Ok(()));
            assert_eq!(diag.usb_mode, UsbPresence::Missing);
            let detail = card(&diag, "hidraw").detail.clone().unwrap();
            assert!(detail.contains("0c45:7040") && detail.contains("v1.0"));

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_ready_with_patched_bpf_and_hidraw_ok() {
            let sys = temp_sysfs("ready");
            setup_mock_c989m_sysfs(&sys, 0xFF);
            let full = write_rule(&sys, "etc", V11_RULE);
            let missing = sys.join("no-such-dir/70-c989m.rules");

            for rule_paths in [vec![full.as_path()], vec![missing.as_path()], vec![]] {
                let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &rule_paths, |p| {
                    assert_eq!(p, Path::new("/dev/hidraw3"));
                    Ok(())
                });

                assert_eq!(diag.usb_mode, UsbPresence::Runtime8006);
                assert_eq!(diag.usb_present, CheckStatus::Ok);
                assert_eq!(diag.hidraw_access, CheckStatus::Ok);
                assert_eq!(diag.hid_bpf_patch, CheckStatus::Ok);
                assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
                assert!(diag.is_ready());
                assert!(!diag.needs_setup());
                assert!(!diag.bpf_missing());
                assert!(diag.checks.iter().all(|c| c.fix_command.is_none()));
            }

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_runtime_ready_but_outdated_8006_only_udev_rule_warns() {
            let sys = temp_sysfs("outdated");
            setup_mock_c989m_sysfs(&sys, 0xFF);
            let v1 = write_rule(&sys, "etc", V1_RULE_8006_ONLY);
            let full_lib = write_rule(&sys, "usrlib", V11_RULE);

            // /etc v1.0 rule shadows a current /usr/lib rule (udev precedence) -> Warning.
            let diag =
                run_linux_diagnostics_at(&sys, Path::new("/dev"), &[&v1, &full_lib], |_| Ok(()));
            assert_eq!(diag.usb_mode, UsbPresence::Runtime8006);
            assert_eq!(diag.usb_present, CheckStatus::Ok);
            assert_eq!(diag.hidraw_access, CheckStatus::Warning);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::Ok);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
            assert!(!diag.is_ready());

            let hidraw = card(&diag, "hidraw");
            assert_eq!(hidraw.status, CheckStatus::Warning);
            assert!(hidraw.summary.contains("0c45:7040"));
            let detail = hidraw.detail.as_deref().unwrap();
            assert!(detail.contains(&v1.display().to_string()));
            assert!(detail.contains("v1.0"));
            assert_eq!(hidraw.fix_command.as_deref(), Some(UDEV_FIX_CMD));

            // Without the /etc override, the current /usr/lib rule is effective -> Ok.
            let diag = run_linux_diagnostics_at(
                &sys,
                Path::new("/dev"),
                &[&sys.join("missing.rules"), &full_lib],
                |_| Ok(()),
            );
            assert_eq!(diag.hidraw_access, CheckStatus::Ok);
            assert!(diag.is_ready());

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_permission_denied_and_stock_rdesc_warning() {
            let sys = temp_sysfs("stock");
            setup_mock_c989m_sysfs(&sys, 0x65);

            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[], eacces);

            assert_eq!(diag.usb_present, CheckStatus::Ok);
            assert_eq!(diag.hidraw_access, CheckStatus::Error);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::Warning);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
            assert!(!diag.is_ready());
            assert!(diag.needs_setup());
            assert!(diag.bpf_missing());

            let hidraw_card = card(&diag, "hidraw");
            assert!(hidraw_card.summary.contains("missing udev rule"));
            let udev_cmd = hidraw_card.fix_command.as_deref().unwrap();
            assert!(udev_cmd.starts_with("printf '%s\\n'"));
            assert!(udev_cmd.contains("ATTRS{idVendor}==\"0c45\""));
            assert!(udev_cmd.contains("ATTRS{idProduct}==\"8006\""));
            assert!(udev_cmd.contains("ATTRS{idProduct}==\"7040\""));
            assert!(udev_cmd.contains("ATTRS{bInterfaceNumber}==\"00\""));
            assert!(udev_cmd.contains("sudo tee /etc/udev/rules.d/70-c989m.rules >/dev/null"));
            assert!(udev_cmd.contains("udevadm control --reload-rules"));
            assert!(udev_cmd.contains("udevadm trigger --subsystem-match=hidraw"));
            assert!(!udev_cmd.contains(" udev/70-c989m.rules"));

            let bpf_card = card(&diag, "hid_bpf");
            let bpf_cmd = bpf_card.fix_command.as_deref().unwrap();
            assert!(bpf_cmd.contains("bpftool btf dump"));
            assert!(bpf_cmd.contains("/tmp/vmlinux.h"));
            assert!(bpf_cmd.contains("-I /tmp"));
            assert!(bpf_cmd.contains("udev-hid-bpf install"));
            assert!(bpf_cmd.contains("0010-CloudNine__C989M.bpf.o"));
            assert!(bpf_card.detail.as_deref().unwrap().contains("libbpf"));

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_bootrom_7040_accessible_warns_and_skips_bpf() {
            let sys = temp_sysfs("bootrom-ok");
            setup_mock_bootrom_sysfs(&sys);
            let full = write_rule(&sys, "etc", V11_RULE);

            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[&full], |p| {
                assert_eq!(p, Path::new("/dev/hidraw5"));
                Ok(())
            });

            assert_eq!(diag.usb_mode, UsbPresence::BootRom7040);
            assert_eq!(diag.usb_present, CheckStatus::Warning);
            assert_eq!(diag.hidraw_access, CheckStatus::Ok);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::NotApplicable);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw5"));
            assert!(!diag.is_ready(), "runtime is unavailable in BootROM mode");
            assert!(!diag.bpf_missing());

            let usb = card(&diag, "usb");
            assert_eq!(usb.status, CheckStatus::Warning);
            assert_eq!(
                usb.summary,
                "Keyboard detected in SONiX Mask-ROM ISP Recovery Mode (0c45:7040) — open System → Firmware Update & Recovery"
            );
            assert!(usb.detail.as_deref().unwrap().contains("SN32F248B"));
            let hidraw = card(&diag, "hidraw");
            assert!(hidraw.fix_command.is_none());
            assert!(hidraw.detail.as_deref().unwrap().contains("0c45:7040"));
            let bpf = card(&diag, "hid_bpf");
            assert_eq!(bpf.status, CheckStatus::NotApplicable);
            assert!(bpf.summary.contains("0c45:7040"));
            assert!(bpf.fix_command.is_none());

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_bootrom_7040_eacces_with_outdated_rule() {
            let sys = temp_sysfs("bootrom-eacces");
            setup_mock_bootrom_sysfs(&sys);
            let v1 = write_rule(&sys, "etc", V1_RULE_8006_ONLY);

            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[&v1], eacces);
            assert_eq!(diag.usb_mode, UsbPresence::BootRom7040);
            assert_eq!(diag.usb_present, CheckStatus::Warning);
            assert_eq!(diag.hidraw_access, CheckStatus::Error);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::NotApplicable);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw5"));

            let hidraw = card(&diag, "hidraw");
            assert!(
                hidraw
                    .summary
                    .contains("Permission denied opening /dev/hidraw5")
            );
            assert!(hidraw.summary.contains("not BootROM 0c45:7040"));
            assert!(hidraw.detail.as_deref().unwrap().contains("v1.0"));
            assert_eq!(hidraw.fix_command.as_deref(), Some(UDEV_FIX_CMD));

            // No rule installed at all: generic missing-rule guidance for the BootROM node.
            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[], eacces);
            let hidraw = card(&diag, "hidraw");
            assert!(hidraw.summary.contains("missing udev rule"));
            assert!(
                hidraw
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("BootROM 0c45:7040")
            );
            assert_eq!(hidraw.fix_command.as_deref(), Some(UDEV_FIX_CMD));

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_prefers_runtime_8006_when_both_pids_enumerate() {
            let sys = temp_sysfs("both");
            setup_mock_c989m_sysfs(&sys, 0xFF);
            setup_mock_bootrom_sysfs_alt(&sys);
            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), &[], |_| Ok(()));
            assert_eq!(diag.usb_mode, UsbPresence::Runtime8006);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
            let _ = fs::remove_dir_all(&sys);
        }

        fn setup_mock_bootrom_sysfs_alt(root: &Path) {
            let if00_usb = root.join("devices/usb2/2-1:1.0");
            let if00_hid = if00_usb.join("0003:0C45:7040.0009");
            fs::create_dir_all(&if00_hid).unwrap();
            fs::write(if00_usb.join("bInterfaceNumber"), "00\n").unwrap();
            fs::write(if00_hid.join("uevent"), "HID_ID=0003:00000C45:00007040\n").unwrap();
            std::os::unix::fs::symlink(&if00_hid, root.join("bus/hid/devices/0003:0C45:7040.0009"))
                .unwrap();
            let hr9 = root.join("class/hidraw/hidraw9");
            fs::create_dir_all(&hr9).unwrap();
            std::os::unix::fs::symlink(&if00_hid, hr9.join("device")).unwrap();
        }

        #[test]
        fn rule_path_directory_is_skipped_for_next_precedence_file() {
            let sys = temp_sysfs("unreadable");
            setup_mock_c989m_sysfs(&sys, 0xFF);
            // A directory at the rule path cannot be read as text.
            let dir_rule = sys.join("rules-as-dir");
            fs::create_dir_all(&dir_rule).unwrap();
            assert_eq!(
                inspect_udev_rules(&[&dir_rule]),
                UdevRuleState::NotInstalled
            );
            let v1 = write_rule(&sys, "etc", V1_RULE_8006_ONLY);
            assert!(matches!(
                inspect_udev_rules(&[&dir_rule, &v1]),
                UdevRuleState::Installed(ref p, cov) if *p == v1 && cov.lacks_bootrom()
            ));
            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn host_diagnostics_is_ready_accepts_not_applicable_on_non_linux() {
            let diag = HostDiagnostics {
                usb_mode: UsbPresence::Runtime8006,
                usb_present: CheckStatus::Ok,
                hidraw_access: CheckStatus::NotApplicable,
                hid_bpf_patch: CheckStatus::NotApplicable,
                hidraw_path: None,
                checks: Vec::new(),
            };
            assert!(diag.is_ready());
            assert!(!diag.needs_setup());
            assert!(!diag.bpf_missing());
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod non_linux {
    use super::{
        BOOTROM_DETAIL, BOOTROM_SUMMARY, CheckStatus, DiagnosticCheck, HostDiagnostics,
        USB_CARD_TITLE, UsbPresence,
    };
    use crate::protocol::{PID_C989M, PID_SONIX_BOOTROM, VID_SONIX};

    pub fn run_non_linux_diagnostics() -> HostDiagnostics {
        let (runtime, bootrom) = hidapi::HidApi::new().map_or((false, false), |api| {
            let mut runtime = false;
            let mut bootrom = false;
            for dev in api.device_list() {
                if dev.vendor_id() == VID_SONIX {
                    runtime |= dev.product_id() == PID_C989M;
                    bootrom |= dev.product_id() == PID_SONIX_BOOTROM;
                }
            }
            (runtime, bootrom)
        });

        let (usb_mode, usb_present, summary, detail) = if runtime {
            (
                UsbPresence::Runtime8006,
                CheckStatus::Ok,
                "Cloud Nine C989M (0c45:8006) detected on USB HID",
                None,
            )
        } else if bootrom {
            (
                UsbPresence::BootRom7040,
                CheckStatus::Warning,
                BOOTROM_SUMMARY,
                Some(BOOTROM_DETAIL.to_owned()),
            )
        } else {
            (
                UsbPresence::Missing,
                CheckStatus::Error,
                "Cloud Nine C989M (0c45:8006 / 0c45:7040) not detected",
                None,
            )
        };

        let checks = vec![
            DiagnosticCheck {
                id: "usb",
                title: USB_CARD_TITLE.to_owned(),
                status: usb_present,
                summary: summary.to_owned(),
                detail,
                fix_command: None,
            },
            DiagnosticCheck {
                id: "hidraw",
                title: "Linux udev HID Access".to_owned(),
                status: CheckStatus::NotApplicable,
                summary: "Not applicable on this operating system".to_owned(),
                detail: None,
                fix_command: None,
            },
            DiagnosticCheck {
                id: "hid_bpf",
                title: "Linux HID-BPF Descriptor Patch".to_owned(),
                status: CheckStatus::NotApplicable,
                summary: "Not applicable on this operating system".to_owned(),
                detail: None,
                fix_command: None,
            },
        ];

        HostDiagnostics {
            usb_mode,
            usb_present,
            hidraw_access: CheckStatus::NotApplicable,
            hid_bpf_patch: CheckStatus::NotApplicable,
            hidraw_path: None,
            checks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPO_UDEV_RULES: &str = include_str!("../../../../udev/70-c989m.rules");

    #[test]
    fn udev_fix_cmd_writes_all_three_repo_rule_lines() {
        let repo_lines: Vec<&str> = REPO_UDEV_RULES
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        assert_eq!(repo_lines, UDEV_RULE_LINES.to_vec());

        let expected_printf_args = UDEV_RULE_LINES.map(|line| format!("'{line}'")).join(" ");
        assert!(UDEV_FIX_CMD.starts_with(&format!("printf '%s\\n' {expected_printf_args} | ")));
        assert!(UDEV_FIX_CMD.contains(&format!("sudo tee {UDEV_RULES_PATH} >/dev/null")));
        assert!(UDEV_FIX_CMD.ends_with(
            "&& sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw"
        ));
        assert_eq!(UDEV_RULE_SEARCH_PATHS[0], UDEV_RULES_PATH);
    }

    #[test]
    fn udev_rule_coverage_parses_current_and_v1_rules() {
        let current = UdevRuleCoverage::parse(REPO_UDEV_RULES);
        assert!(current.is_complete());
        assert!(!current.lacks_bootrom());
        assert!(UdevRuleCoverage::parse(&UDEV_RULE_LINES.join("\n")).is_complete());

        let v1 = UdevRuleCoverage::parse(
            "# old rule; 0c45:7040 is not covered\n# ATTRS{idVendor}==\"0c45\", ATTRS{idProduct}==\"7040\"\nSUBSYSTEM==\"hidraw\", ATTRS{idVendor}==\"0c45\", ATTRS{idProduct}==\"8006\", TAG+=\"uaccess\"\n",
        );
        assert!(v1.runtime_8006 && v1.uaccess && !v1.bootrom_7040);
        assert!(v1.lacks_bootrom());
        assert!(!v1.is_complete());

        // Whitespace- and case-insensitive; foreign vendors do not count.
        let spaced = UdevRuleCoverage::parse(
            "  subsystem == \"hidraw\" , attrs{IDVENDOR} == \"0C45\" , attrs{idproduct} == \"7040\"\nATTRS{idVendor}==\"1234\", ATTRS{idProduct}==\"8006\"\n",
        );
        assert!(spaced.bootrom_7040);
        assert!(!spaced.runtime_8006);
        assert!(!spaced.lacks_bootrom());
        assert_eq!(UdevRuleCoverage::parse(""), UdevRuleCoverage::default());
    }
}
