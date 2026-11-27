//! The mouse report: what a mouse says about itself, every profile sector
//! it holds and the HID++ messages exchanged while reading it, as plain
//! text. A user whose mouse is not yet tested shares it (pasted into a
//! GitHub issue), so support for the mouse can be checked or added without
//! having the mouse.
//!
//! The report never holds the mouse's unit id (feature 0x0003 function 0,
//! bytes 1–4, which the engine zeroes in the traffic, with the unexplained
//! end of each firmware info reply) or anything about
//! the computer beyond the OS name. Profile names, which users type
//! themselves, can be blanked when the profile format is known.

use std::fmt::Write;

use crate::profile::{self, parse_directory, sector_crc_ok};

/// What a dumped sector holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectorKind {
    /// The user profile directory (sector 0).
    Directory,
    /// A user profile slot.
    User,
    /// The factory profile directory (sector 0x0100).
    FactoryDirectory,
    /// A factory profile; it carries no CRC.
    Factory,
}

impl SectorKind {
    fn label(self) -> &'static str {
        match self {
            Self::Directory => "directory",
            Self::User => "user profile",
            Self::FactoryDirectory => "factory directory (entries only)",
            Self::Factory => "factory profile",
        }
    }
}

/// One sector as read, or why it could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectorDump {
    pub sector: u16,
    pub kind: SectorKind,
    pub bytes: Result<Vec<u8>, String>,
}

/// One entry of the feature table (feature 0x0001).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeatureEntry {
    pub index: u8,
    pub id: u16,
    /// Flags: obsolete, hidden, engineering (bits 7, 6, 5).
    pub flags: u8,
    pub version: u8,
}

/// One firmware entity (feature 0x0003 function 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firmware {
    /// 0 main application, 1 bootloader, 2 hardware, others as reported.
    pub kind: u8,
    /// Three letters, such as "RQM"; empty for hardware.
    pub name: String,
    /// "70.01.B0012", or the hardware revision.
    pub version: String,
}

/// What feature 0x0003 says about the mouse, without its unit id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// Bit field of the connections the model ids belong to (bit 0
    /// Bluetooth, 1 Bluetooth LE, 2 Lightspeed / Unifying, 3 USB).
    pub transports: u16,
    /// Up to three product ids, one per transport in `transports`.
    pub model_ids: [u16; 3],
    pub extended_model_id: u8,
    pub firmware: Vec<Firmware>,
}

/// One HID report, in the order it crossed the interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Traffic {
    Sent(Vec<u8>),
    Received(Vec<u8>),
}

/// Everything a report holds. [`render`] turns it into text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MouseReport {
    /// The app's version ("0.6.0").
    pub app_version: String,
    /// "linux" or "macos".
    pub os: String,
    /// "cable" or "receiver slot 2".
    pub connection: String,
    /// From feature 0x0005.
    pub name: Option<String>,
    /// HID++ protocol version (major, minor) from the ping.
    pub protocol: Option<(u8, u8)>,
    pub identity: Option<Identity>,
    pub features: Vec<FeatureEntry>,
    /// The raw reply of feature 0x8100 function 0.
    pub description: Option<Vec<u8>>,
    /// Whether the app can edit the profiles; the error says why not.
    /// The profile names can be blanked only when it can.
    pub supported: Option<Result<(), String>>,
    /// What the app makes of the mouse: (subject, value) lines.
    pub summary: Vec<(String, String)>,
    pub sectors: Vec<SectorDump>,
    /// Everything sent and received while reading, except the memory reads
    /// (their contents are in `sectors`).
    pub traffic: Vec<Traffic>,
    /// What went wrong while reading; the report goes on regardless.
    pub errors: Vec<String>,
}

impl MouseReport {
    /// Whether [`render`] can blank the profile names: only where the
    /// profile format, and so the place of the name, is known.
    pub fn names_blankable(&self) -> bool {
        matches!(self.supported, Some(Ok(())))
    }
}

/// Bytes per row of a sector dump.
const ROW_BYTES: usize = 32;

/// The report as text. With `blank_names`, the profile name of each user
/// sector is overwritten with 0xff where [`MouseReport::names_blankable`];
/// the CRC shown is that of the sector as read.
pub fn render(report: &MouseReport, blank_names: bool) -> String {
    let mut out = String::new();
    // Writing to a String cannot fail.
    let mut line = |text: String| {
        out.push_str(&text);
        out.push('\n');
    };
    line("# Cheese mouse report".into());
    line(format!("app = {}", report.app_version));
    line(format!("os = {}", report.os));
    line(format!("connection = {}", report.connection));
    if let Some(name) = &report.name {
        line(format!("name = {name}"));
    }
    if let Some((major, minor)) = report.protocol {
        line(format!("hidpp = {major}.{minor}"));
    }

    line(String::new());
    line("[identity]".into());
    match &report.identity {
        Some(id) => {
            line(format!(
                "model ids = {:04x} {:04x} {:04x}",
                id.model_ids[0], id.model_ids[1], id.model_ids[2]
            ));
            line(format!("transports = {:#06x}", id.transports));
            line(format!("extended model id = {:#04x}", id.extended_model_id));
            for fw in &id.firmware {
                let name = fw.name.trim();
                let text = if name.is_empty() {
                    fw.version.clone()
                } else {
                    format!("{name} {}", fw.version)
                };
                line(format!("firmware {} = {text}", fw.kind));
            }
        }
        None => line("none (no feature 0x0003)".into()),
    }

    line(String::new());
    line("[features]".into());
    line("# index id flags version".into());
    for f in &report.features {
        line(format!(
            "{:02x} {:04x} {:02x} {}",
            f.index, f.id, f.flags, f.version
        ));
    }

    line(String::new());
    line("[memory]".into());
    match &report.description {
        Some(d) => line(format!("description = {}", hex_bytes(d))),
        None => line("description = none".into()),
    }
    match &report.supported {
        Some(Ok(())) => line("supported = yes".into()),
        Some(Err(why)) => line(format!("supported = no: {why}")),
        None => line("supported = unknown".into()),
    }

    line(String::new());
    line("[app reads]".into());
    for (subject, value) in &report.summary {
        line(format!("{subject} = {value}"));
    }

    line(String::new());
    line("[errors]".into());
    if report.errors.is_empty() {
        line("none".into());
    }
    for error in &report.errors {
        line(error.clone());
    }

    line(String::new());
    line("[sectors]".into());
    let blank = blank_names && report.names_blankable();
    if blank {
        line("# profile names are blanked (ff); the CRC is that of the sector as read".into());
    } else if blank_names {
        line("# profile names are included: their place in this format is not known".into());
    }
    let listed = report
        .sectors
        .iter()
        .find(|s| s.kind == SectorKind::Directory)
        .and_then(|s| s.bytes.as_ref().ok())
        .filter(|bytes| sector_crc_ok(bytes))
        .map(|bytes| parse_directory(bytes));
    for dump in &report.sectors {
        let mut title = format!("{:#06x} {}", dump.sector, dump.kind.label());
        let bytes = match &dump.bytes {
            Ok(bytes) => bytes,
            Err(e) => {
                line(format!("{title}: {e}"));
                continue;
            }
        };
        match dump.kind {
            SectorKind::Directory | SectorKind::User => {
                let crc = if sector_crc_ok(bytes) { "ok" } else { "bad" };
                let _ = write!(title, ", crc {crc}");
            }
            SectorKind::FactoryDirectory | SectorKind::Factory => {}
        }
        if dump.kind == SectorKind::User
            && let Some(entries) = &listed
        {
            let state = match entries.iter().find(|e| e.sector == dump.sector) {
                Some(e) if e.enabled => "listed, enabled",
                Some(_) => "listed, disabled",
                None => "not listed",
            };
            let _ = write!(title, ", {state}");
        }
        let mut bytes = bytes.clone();
        if blank && dump.kind == SectorKind::User {
            profile::blank_name(&mut bytes);
        }
        line(title);
        for (i, row) in bytes.chunks(ROW_BYTES).enumerate() {
            line(format!("  {:03x}  {}", i * ROW_BYTES, hex_bytes(row)));
        }
    }

    line(String::new());
    line("[traffic]".into());
    line("# > sent, < received; trailing zeros left out; memory reads are in [sectors];".into());
    line("# 0x0003 replies: the unit id and the end of firmware info are left out (zeros)".into());
    for t in &report.traffic {
        let (mark, bytes) = match t {
            Traffic::Sent(b) => ('>', b),
            Traffic::Received(b) => ('<', b),
        };
        let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        line(format!("{mark} {}", hex_bytes(&bytes[..end])));
    }
    out
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 3);
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 {
            text.push(' ');
        }
        let _ = write!(text, "{b:02x}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{DirectoryEntry, PROFILE_SIZE, build_directory, seal_sector};

    /// A user sector named "Secret" (UTF-16LE at 160), sealed.
    fn named_sector() -> Vec<u8> {
        let mut sector = vec![0u8; PROFILE_SIZE];
        sector[160..208].fill(0xff);
        for (i, c) in "Secret".encode_utf16().enumerate() {
            sector[160 + i * 2..162 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        sector[172] = 0;
        sector[173] = 0;
        seal_sector(&mut sector);
        sector
    }

    const SECRET_HEX: &str = "53 00 65 00 63 00 72 00 65 00 74 00";

    fn report(supported: Result<(), String>) -> MouseReport {
        let directory = build_directory(
            &[DirectoryEntry {
                sector: 1,
                enabled: true,
            }],
            PROFILE_SIZE,
        );
        MouseReport {
            app_version: "0.6.0".into(),
            os: "linux".into(),
            connection: "receiver slot 1".into(),
            supported: Some(supported),
            sectors: vec![
                SectorDump {
                    sector: 0,
                    kind: SectorKind::Directory,
                    bytes: Ok(directory),
                },
                SectorDump {
                    sector: 1,
                    kind: SectorKind::User,
                    bytes: Ok(named_sector()),
                },
                SectorDump {
                    sector: 2,
                    kind: SectorKind::User,
                    bytes: Err("hidpp error".into()),
                },
            ],
            traffic: vec![
                Traffic::Sent(vec![0x11, 1, 0, 0x1b, 0, 0, 0x5a, 0, 0]),
                Traffic::Received(vec![0x11, 1, 0, 0x1b, 4, 2, 0x5a, 0]),
            ],
            ..MouseReport::default()
        }
    }

    #[test]
    fn names_are_blanked_when_asked_and_the_format_is_known() {
        let text = render(&report(Ok(())), true);
        assert!(!text.contains(SECRET_HEX));
        // The CRC is still that of the sector as read.
        assert!(text.contains("0x0001 user profile, crc ok, listed, enabled"));
        assert!(render(&report(Ok(())), false).contains(SECRET_HEX));
    }

    #[test]
    fn names_stay_when_the_format_is_unknown_and_the_report_says_so() {
        let text = render(&report(Err("format 9".into())), true);
        assert!(text.contains(SECRET_HEX));
        assert!(text.contains("profile names are included"));
        assert!(text.contains("supported = no: format 9"));
    }

    #[test]
    fn unreadable_sectors_and_traffic_are_shown() {
        let text = render(&report(Ok(())), true);
        assert!(text.contains("0x0002 user profile: hidpp error"));
        assert!(text.contains("> 11 01 00 1b 00 00 5a\n"));
        assert!(text.contains("< 11 01 00 1b 04 02 5a\n"));
    }

    #[test]
    fn blanking_leaves_a_short_sector_alone() {
        let mut short = vec![1u8; 100];
        profile::blank_name(&mut short);
        assert!(short.iter().all(|&b| b == 1));
    }
}
