//! Read-only host environment diagnostics (Linux USB, `udev` `hidraw`, and `HID-BPF` checks).

/// Status level for an individual host environment diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CheckStatus {
    /// Check passed cleanly.
    Ok,
    /// Optional feature or non-blocking issue detected (e.g. missing F13-F24 HID-BPF fixup).
    Warning,
    /// Blocking issue preventing live hardware communication (e.g. unplugged or permission denied).
    Error,
    /// Check does not apply on this operating system.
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

/// Aggregated read-only environment diagnostics for the Cloud Nine C989M.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostDiagnostics {
    /// USB device (`0c45:8006`) enumeration status.
    pub usb_present: CheckStatus,
    /// Non-root `O_RDWR` access to `if00` `/dev/hidraw*`.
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

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, OpenOptions};
    use std::io;
    use std::path::{Path, PathBuf};

    use super::{CheckStatus, DiagnosticCheck, HostDiagnostics};

    const UDEV_FIX_CMD: &str = r#"printf '%s\n' 'SUBSYSTEM=="hidraw", ATTRS{idVendor}=="0c45", ATTRS{idProduct}=="8006", ENV{C989M_HIDRAW}="1"' 'SUBSYSTEM=="hidraw", ENV{C989M_HIDRAW}=="1", ATTRS{bInterfaceNumber}=="00", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-c989m.rules >/dev/null && sudo udevadm control --reload-rules && sudo udevadm trigger --subsystem-match=hidraw"#;
    const BPF_FIX_CMD: &str = "BPF_DIR=$([ -d bpf ] && echo bpf || echo /usr/share/c989m-linux/bpf) && bpftool btf dump file /sys/kernel/btf/vmlinux format c > /tmp/vmlinux.h && clang -O2 -g -target bpf -I /tmp -I \"$BPF_DIR\" -c \"$BPF_DIR/0010-CloudNine__C989M.bpf.c\" -o /tmp/0010-CloudNine__C989M.bpf.o && sudo udev-hid-bpf install /tmp/0010-CloudNine__C989M.bpf.o";

    const IF00_RDESC_LEN: usize = 79;
    const RDESC_PATCHED: [u8; 3] = [0x2A, 0xFF, 0x00];
    const RDESC_STOCK: [u8; 3] = [0x2A, 0x65, 0x00];

    pub fn run_linux_diagnostics() -> HostDiagnostics {
        run_linux_diagnostics_at(Path::new("/sys"), Path::new("/dev"), |dev_path| {
            // Read-only permission check: opens O_RDWR without writing bytes or issuing ioctls.
            OpenOptions::new().read(true).write(true).open(dev_path)?;
            Ok(())
        })
    }

    fn is_c989m_hid_dir_name(name: &str) -> bool {
        name.to_ascii_lowercase().contains(":0c45:8006.")
    }

    fn uevent_matches_c989m(uevent_path: &Path) -> bool {
        fs::read_to_string(uevent_path).is_ok_and(|content| {
            let low = content.to_ascii_lowercase();
            low.contains("00000c45:00008006") || low.contains("0c45:8006")
        })
    }

    fn find_c989m_hid_devices(sysfs_root: &Path) -> Vec<PathBuf> {
        let hid_root = sysfs_root.join("bus").join("hid").join("devices");
        let Ok(entries) = fs::read_dir(&hid_root) else {
            return Vec::new();
        };

        let mut matches = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name_match = entry
                .file_name()
                .to_str()
                .is_some_and(is_c989m_hid_dir_name);
            if name_match || uevent_matches_c989m(&path.join("uevent")) {
                matches.push(path);
            }
        }
        matches.sort();
        matches
    }

    fn is_interface_00(device_dir: &Path) -> bool {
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

        // Fallback: if00 has the unique 79-byte Boot/Vendor report descriptor (if01 is 268 bytes).
        fs::read(device_dir.join("report_descriptor"))
            .is_ok_and(|bytes| bytes.len() == IF00_RDESC_LEN)
    }

    fn find_if00_hidraw_name(sysfs_root: &Path, hid_devices: &[PathBuf]) -> Option<String> {
        // Primary path: /sys/class/hidraw/hidraw*
        let hidraw_class = sysfs_root.join("class").join("hidraw");
        if let Ok(entries) = fs::read_dir(&hidraw_class) {
            let mut candidates: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            candidates.sort();

            for entry_path in candidates {
                let device_dir = entry_path.join("device");
                if !uevent_matches_c989m(&device_dir.join("uevent")) {
                    continue;
                }
                if !is_interface_00(&device_dir) {
                    continue;
                }
                if let Some(name) = entry_path.file_name().and_then(|n| n.to_str()) {
                    return Some(name.to_owned());
                }
            }
        }

        // Secondary path: /sys/bus/hid/devices/*0C45:8006*/hidraw/hidraw*
        for hid_dev in hid_devices {
            if !is_interface_00(hid_dev) {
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
        for hid_dev in hid_devices {
            if let Ok(bytes) = fs::read(hid_dev.join("report_descriptor"))
                && bytes.len() == IF00_RDESC_LEN
            {
                return Some(bytes);
            }
        }
        None
    }

    fn check_usb(hid_devices: &[PathBuf]) -> (CheckStatus, DiagnosticCheck) {
        if hid_devices.is_empty() {
            (
                CheckStatus::Error,
                DiagnosticCheck {
                    id: "usb",
                    title: "USB Device (0c45:8006)".to_owned(),
                    status: CheckStatus::Error,
                    summary: "Cloud Nine C989M (0c45:8006) not detected".to_owned(),
                    detail: Some(
                        "Connect the keyboard over USB and click Re-check, or explore in Demo Mode."
                            .to_owned(),
                    ),
                    fix_command: None,
                },
            )
        } else {
            (
                CheckStatus::Ok,
                DiagnosticCheck {
                    id: "usb",
                    title: "USB Device (0c45:8006)".to_owned(),
                    status: CheckStatus::Ok,
                    summary: "Cloud Nine C989M (0c45:8006) detected on USB HID".to_owned(),
                    detail: Some(format!(
                        "Found {} HID interface(s) under /sys/bus/hid/devices.",
                        hid_devices.len()
                    )),
                    fix_command: None,
                },
            )
        }
    }

    fn check_hidraw<F>(
        sysfs_root: &Path,
        dev_root: &Path,
        hid_devices: &[PathBuf],
        probe_open: F,
    ) -> (CheckStatus, Option<String>, DiagnosticCheck)
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        if hid_devices.is_empty() {
            return (
                CheckStatus::Error,
                None,
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Error,
                    summary: "Waiting for USB keyboard before checking /dev/hidraw* permissions"
                        .to_owned(),
                    detail: None,
                    fix_command: Some(UDEV_FIX_CMD.to_owned()),
                },
            );
        }

        let Some(node_name) = find_if00_hidraw_name(sysfs_root, hid_devices) else {
            return (
                CheckStatus::Error,
                None,
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Error,
                    summary: "C989M configuration interface if00 (/dev/hidraw*) not found"
                        .to_owned(),
                    detail: Some(
                        "Ensure the hidraw kernel module is loaded and udev/70-c989m.rules is installed."
                            .to_owned(),
                    ),
                    fix_command: Some(UDEV_FIX_CMD.to_owned()),
                },
            );
        };

        let full_path = dev_root.join(&node_name);
        let display_path = full_path.display().to_string();

        match probe_open(&full_path) {
            Ok(()) => (
                CheckStatus::Ok,
                Some(display_path.clone()),
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Ok,
                    summary: format!("Non-root read/write access to {display_path} is enabled"),
                    detail: Some(
                        "Configuration interface if00 opened cleanly with O_RDWR (uaccess ACL active)."
                            .to_owned(),
                    ),
                    fix_command: None,
                },
            ),
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => (
                CheckStatus::Error,
                Some(display_path.clone()),
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Error,
                    summary: format!(
                        "Permission denied opening {display_path} (missing udev rule)"
                    ),
                    detail: Some(
                        "Install udev/70-c989m.rules so systemd-logind grants uaccess ACL on if00 without sudo."
                            .to_owned(),
                    ),
                    fix_command: Some(UDEV_FIX_CMD.to_owned()),
                },
            ),
            Err(err) => (
                CheckStatus::Error,
                Some(display_path.clone()),
                DiagnosticCheck {
                    id: "hidraw",
                    title: "Non-Root HID Access (udev)".to_owned(),
                    status: CheckStatus::Error,
                    summary: format!("Unable to open {display_path}: {err}"),
                    detail: Some(
                        "Verify udev/70-c989m.rules is installed and replug the keyboard if needed."
                            .to_owned(),
                    ),
                    fix_command: Some(UDEV_FIX_CMD.to_owned()),
                },
            ),
        }
    }

    fn check_hid_bpf(hid_devices: &[PathBuf]) -> (CheckStatus, DiagnosticCheck) {
        if hid_devices.is_empty() {
            return (
                CheckStatus::NotApplicable,
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13–F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::NotApplicable,
                    summary: "Connect C989M to inspect the 79-byte if00 HID report descriptor"
                        .to_owned(),
                    detail: None,
                    fix_command: None,
                },
            );
        }

        let Some(desc) = inspect_if00_rdesc(hid_devices) else {
            return (
                CheckStatus::Warning,
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13–F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::Warning,
                    summary: "Unable to read 79-byte if00 report_descriptor from sysfs".to_owned(),
                    detail: Some(
                        "Cannot verify whether F13–F24 HID-BPF fixup is active.".to_owned(),
                    ),
                    fix_command: Some(BPF_FIX_CMD.to_owned()),
                },
            );
        };

        let slice = [desc[59], desc[60], desc[61]];
        if slice == RDESC_PATCHED {
            (
                CheckStatus::Ok,
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13–F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::Ok,
                    summary: "F13–F24 HID-BPF descriptor patch active (Usage Max = 0xFF)"
                        .to_owned(),
                    detail: Some(
                        "79-byte if00 report_descriptor[59..62] == 2a ff 00; Linux hid-input passes F13–F24."
                            .to_owned(),
                    ),
                    fix_command: None,
                },
            )
        } else if slice == RDESC_STOCK {
            (
                CheckStatus::Warning,
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13–F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::Warning,
                    summary:
                        "Stock HID descriptor caps keys at Usage 0x65 (F13–F24 dropped by Linux hid-input)"
                            .to_owned(),
                    detail: Some(
                        "79-byte if00 report_descriptor[59..62] == 2a 65 00. Requires clang, bpftool, libbpf, and udev-hid-bpf to compile and install the F13–F24 descriptor patch."
                            .to_owned(),
                    ),
                    fix_command: Some(BPF_FIX_CMD.to_owned()),
                },
            )
        } else {
            (
                CheckStatus::Warning,
                DiagnosticCheck {
                    id: "hid_bpf",
                    title: "F13–F24 Descriptor Patch (HID-BPF)".to_owned(),
                    status: CheckStatus::Warning,
                    summary: format!(
                        "Unexpected 79-byte if00 descriptor bytes at 59..62: {:02x} {:02x} {:02x}",
                        slice[0], slice[1], slice[2]
                    ),
                    detail: Some("Expected 2a ff 00 (patched) or 2a 65 00 (stock).".to_owned()),
                    fix_command: Some(BPF_FIX_CMD.to_owned()),
                },
            )
        }
    }

    pub fn run_linux_diagnostics_at<F>(
        sysfs_root: &Path,
        dev_root: &Path,
        probe_open: F,
    ) -> HostDiagnostics
    where
        F: Fn(&Path) -> io::Result<()>,
    {
        let hid_devices = find_c989m_hid_devices(sysfs_root);
        let (usb_present, usb_check) = check_usb(&hid_devices);
        let (hidraw_access, hidraw_path, hidraw_check) =
            check_hidraw(sysfs_root, dev_root, &hid_devices, probe_open);
        let (hid_bpf_patch, bpf_check) = check_hid_bpf(&hid_devices);

        HostDiagnostics {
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

        #[test]
        fn linux_diagnostics_unplugged_device() {
            let sys = temp_sysfs("unplugged");
            fs::create_dir_all(sys.join("bus/hid/devices")).unwrap();
            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), |_| Ok(()));

            assert_eq!(diag.usb_present, CheckStatus::Error);
            assert_eq!(diag.hidraw_access, CheckStatus::Error);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::NotApplicable);
            assert!(diag.hidraw_path.is_none());
            assert!(!diag.is_ready());
            assert!(diag.needs_setup());
            assert!(!diag.bpf_missing());
            assert_eq!(diag.checks.len(), 3);

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_ready_with_patched_bpf_and_hidraw_ok() {
            let sys = temp_sysfs("ready");
            setup_mock_c989m_sysfs(&sys, 0xFF);

            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), |p| {
                assert_eq!(p, Path::new("/dev/hidraw3"));
                Ok(())
            });

            assert_eq!(diag.usb_present, CheckStatus::Ok);
            assert_eq!(diag.hidraw_access, CheckStatus::Ok);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::Ok);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
            assert!(diag.is_ready());
            assert!(!diag.needs_setup());
            assert!(!diag.bpf_missing());
            assert!(diag.checks.iter().all(|c| c.fix_command.is_none()));

            let _ = fs::remove_dir_all(&sys);
        }

        #[test]
        fn linux_diagnostics_permission_denied_and_stock_rdesc_warning() {
            let sys = temp_sysfs("stock");
            setup_mock_c989m_sysfs(&sys, 0x65);

            let diag = run_linux_diagnostics_at(&sys, Path::new("/dev"), |_| {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "permission denied",
                ))
            });

            assert_eq!(diag.usb_present, CheckStatus::Ok);
            assert_eq!(diag.hidraw_access, CheckStatus::Error);
            assert_eq!(diag.hid_bpf_patch, CheckStatus::Warning);
            assert_eq!(diag.hidraw_path.as_deref(), Some("/dev/hidraw3"));
            assert!(!diag.is_ready());
            assert!(diag.needs_setup());
            assert!(diag.bpf_missing());

            let hidraw_card = diag.checks.iter().find(|c| c.id == "hidraw").unwrap();
            let udev_cmd = hidraw_card.fix_command.as_deref().unwrap();
            assert!(udev_cmd.starts_with("printf '%s\\n'"));
            assert!(udev_cmd.contains("ATTRS{idVendor}==\"0c45\""));
            assert!(udev_cmd.contains("ATTRS{idProduct}==\"8006\""));
            assert!(udev_cmd.contains("ATTRS{bInterfaceNumber}==\"00\""));
            assert!(udev_cmd.contains("sudo tee /etc/udev/rules.d/70-c989m.rules >/dev/null"));
            assert!(udev_cmd.contains("udevadm control --reload-rules"));
            assert!(udev_cmd.contains("udevadm trigger --subsystem-match=hidraw"));
            assert!(!udev_cmd.contains(" udev/70-c989m.rules"));

            let bpf_card = diag.checks.iter().find(|c| c.id == "hid_bpf").unwrap();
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
        fn host_diagnostics_is_ready_accepts_not_applicable_on_non_linux() {
            let diag = HostDiagnostics {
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
    use super::{CheckStatus, DiagnosticCheck, HostDiagnostics};
    use crate::protocol::{PID_C989M, VID_SONIX};

    pub fn run_non_linux_diagnostics() -> HostDiagnostics {
        let usb_found = hidapi::HidApi::new().is_ok_and(|api| {
            api.device_list()
                .any(|dev| dev.vendor_id() == VID_SONIX && dev.product_id() == PID_C989M)
        });

        let usb_present = if usb_found {
            CheckStatus::Ok
        } else {
            CheckStatus::Error
        };

        let checks = vec![
            DiagnosticCheck {
                id: "usb",
                title: "USB Device (0c45:8006)".to_owned(),
                status: usb_present,
                summary: if usb_found {
                    "Cloud Nine C989M (0c45:8006) detected on USB HID".to_owned()
                } else {
                    "Cloud Nine C989M (0c45:8006) not detected".to_owned()
                },
                detail: None,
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
            usb_present,
            hidraw_access: CheckStatus::NotApplicable,
            hid_bpf_patch: CheckStatus::NotApplicable,
            hidraw_path: None,
            checks,
        }
    }
}
