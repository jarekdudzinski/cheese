//! Everything that differs between Windows, macOS and Linux. Nothing else in
//! the project branches on the OS.
//!
//! Linux reads `/dev/hidraw*` directly and macOS goes through hidapi, both
//! behind the [`Transport`](crate::device::Transport) trait. Windows cannot
//! reach the mouse yet.

use std::path::PathBuf;

use crate::Discovery;

/// The app's name as shown to the user and used for its settings folder.
pub const APP_NAME: &str = "Cheese";

/// The window's app id (Wayland) and class (X11). It names the launcher
/// entry and icon (`cheese-mouse.desktop`), and differs from plain
/// "cheese", which GNOME's webcam app uses.
pub const APP_ID: &str = "cheese-mouse";

/// The folder for the log: `%APPDATA%\Cheese` on Windows,
/// `~/Library/Application Support/Cheese` on macOS,
/// `~/.config/cheese` on Linux. `None` if the OS reports no home.
pub fn settings_dir() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    let name = if cfg!(any(target_os = "windows", target_os = "macos")) {
        APP_NAME.to_string()
    } else {
        APP_NAME.to_lowercase().replace(' ', "-")
    };
    Some(base.config_dir().join(name))
}

/// Opens every Logitech HID++ interface on the system. Slow (opens device
/// files); call it on a worker thread.
pub fn discover() -> Discovery {
    #[cfg(target_os = "linux")]
    {
        linux::discover()
    }
    #[cfg(target_os = "macos")]
    {
        macos::discover()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Discovery {
            nodes: Vec::new(),
            problems: vec!["This version can only reach the mouse on Linux and macOS.".to_owned()],
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, ErrorKind, Read, Write};
    use std::path::Path;
    use std::time::Duration;

    use cheese_core::hidpp;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    use crate::Discovery;
    use crate::device::{Node, Transport};

    const LOGITECH_VENDOR: u32 = 0x046d;
    /// Largest report a HID++ interface sends.
    const MAX_REPORT: usize = 64;

    pub fn discover() -> Discovery {
        let mut discovery = Discovery {
            nodes: Vec::new(),
            problems: Vec::new(),
        };
        let Ok(entries) = fs::read_dir("/sys/class/hidraw") else {
            discovery
                .problems
                .push("/sys/class/hidraw could not be read.".to_owned());
            return discovery;
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by_key(|n| {
            n.trim_start_matches("hidraw")
                .parse::<u32>()
                .unwrap_or(u32::MAX)
        });
        for name in names {
            let device = Path::new("/sys/class/hidraw").join(&name).join("device");
            if !is_logitech_hidpp(&device) {
                continue;
            }
            let path = Path::new("/dev").join(&name);
            match OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => discovery.nodes.push(Node {
                    label: path.display().to_string(),
                    transport: Box::new(Hidraw { file }),
                }),
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    discovery.problems.push(format!(
                        "No permission to open {}. Install the udev rule from packaging/linux/ and plug the receiver in again.",
                        path.display()
                    ));
                }
                Err(e) => discovery
                    .problems
                    .push(format!("{} could not be opened: {e}", path.display())),
            }
        }
        discovery
    }

    /// A Logitech interface that speaks HID++, and not one of the per-device
    /// nodes the kernel driver adds below a receiver (those would show the
    /// same mouse twice; the receiver's own node reaches it).
    fn is_logitech_hidpp(device: &Path) -> bool {
        let Ok(uevent) = fs::read_to_string(device.join("uevent")) else {
            return false;
        };
        let vendor = uevent
            .lines()
            .find_map(|l| l.strip_prefix("HID_ID="))
            .and_then(|id| id.split(':').nth(1))
            .and_then(|v| u32::from_str_radix(v, 16).ok());
        if vendor != Some(LOGITECH_VENDOR) {
            return false;
        }
        let nested = fs::canonicalize(device)
            .ok()
            .and_then(|real| real.parent().map(|p| p.join("uevent")))
            .and_then(|parent| fs::read_to_string(parent).ok())
            .is_some_and(|text| text.lines().any(|l| l.starts_with("HID_ID=")));
        if nested {
            return false;
        }
        fs::read(device.join("report_descriptor"))
            .is_ok_and(|descriptor| hidpp::descriptor_has_hidpp(&descriptor))
    }

    struct Hidraw {
        file: File,
    }

    impl Transport for Hidraw {
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            self.file.write_all(report)
        }

        fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            let timeout = Timespec {
                tv_sec: timeout.as_secs() as _,
                tv_nsec: timeout.subsec_nanos() as _,
            };
            let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
            let ready = loop {
                match poll(&mut fds, Some(&timeout)) {
                    Err(rustix::io::Errno::INTR) => continue,
                    other => break other?,
                }
            };
            if ready == 0 {
                return Ok(None);
            }
            let revents = fds[0].revents();
            if revents.intersects(PollFlags::HUP | PollFlags::ERR)
                && !revents.contains(PollFlags::IN)
            {
                return Err(io::Error::new(
                    ErrorKind::NotConnected,
                    "the receiver was unplugged",
                ));
            }
            let mut buffer = [0u8; MAX_REPORT];
            let n = self.file.read(&mut buffer)?;
            Ok(Some(buffer[..n].to_vec()))
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::io;
    use std::time::Duration;

    use cheese_core::hidpp;
    use hidapi::{HidApi, HidDevice, HidError};

    use crate::Discovery;
    use crate::device::{Node, Transport};

    const LOGITECH_VENDOR: u16 = 0x046d;
    /// The vendor usage page and usage under which receivers and cabled mice
    /// declare HID++ long reports. macOS lists one entry per usage, so this
    /// picks the HID++ interface without opening the others (opening a
    /// keyboard or mouse interface needs the Input Monitoring permission).
    const HIDPP_USAGE_PAGE: u16 = 0xff00;
    const HIDPP_LONG_USAGE: u16 = 0x0002;
    /// Largest report a HID++ interface sends.
    const MAX_REPORT: usize = 64;

    pub fn discover() -> Discovery {
        let mut discovery = Discovery {
            nodes: Vec::new(),
            problems: Vec::new(),
        };
        // Listing opens nothing.
        let api = match HidApi::new() {
            Ok(api) => api,
            Err(e) => {
                discovery
                    .problems
                    .push(format!("The USB devices could not be listed: {e}"));
                return discovery;
            }
        };
        for info in api.device_list().filter(|info| {
            info.vendor_id() == LOGITECH_VENDOR
                && info.usage_page() == HIDPP_USAGE_PAGE
                && info.usage() == HIDPP_LONG_USAGE
        }) {
            let label = format!(
                "{} ({:04x}:{:04x})",
                info.product_string().unwrap_or("Logitech device"),
                info.vendor_id(),
                info.product_id()
            );
            // The build shares devices (`macos-shared-device`), so opening
            // never takes the receiver away from the system.
            match info.open_device(&api) {
                Ok(device) => discovery.nodes.push(Node {
                    label,
                    transport: Box::new(Hid { device }),
                }),
                Err(e) => discovery.problems.push(format!(
                    "{label} could not be opened: {e}. If macOS blocked it, allow Cheese under System Settings > Privacy & Security > Input Monitoring, then open Cheese again."
                )),
            }
        }
        discovery
    }

    struct Hid {
        device: HidDevice,
    }

    impl Transport for Hid {
        fn write(&mut self, report: &[u8]) -> io::Result<()> {
            debug_assert_eq!(report.first(), Some(&hidpp::REPORT_LONG));
            self.device.write(report).map(drop).map_err(to_io)
        }

        fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            // Rounded up, so a wait under a millisecond does not become none.
            let millis = i32::try_from(timeout.as_micros().div_ceil(1000)).unwrap_or(i32::MAX);
            let mut buffer = [0u8; MAX_REPORT];
            let n = self
                .device
                .read_timeout(&mut buffer, millis)
                .map_err(to_io)?;
            Ok((n > 0).then(|| buffer[..n].to_vec()))
        }
    }

    /// hidapi reports an unplugged receiver only as a failed read or write.
    fn to_io(e: HidError) -> io::Error {
        io::Error::other(format!(
            "the receiver could not be reached (was it unplugged?): {e}"
        ))
    }
}
