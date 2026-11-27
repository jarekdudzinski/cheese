//! Making a mouse report (see `cheese_core::report`): reads what the mouse
//! says about itself and every profile sector, then reads it once more as
//! the app does, recording all HID++ traffic on the way.
//!
//! Unlike loading, this does not stop at a profile format the app cannot
//! edit: that is when a report is needed most. Each part that fails is
//! noted in the report and the rest is still read.

use std::io;
use std::time::Duration;

use cheese_core::hidpp::{self, feature};
use cheese_core::profile::{DIRECTORY_SECTOR, ROM_DIRECTORY_SECTOR, parse_directory};
use cheese_core::report::{
    FeatureEntry, Firmware, Identity, MouseReport, SectorDump, SectorKind, Traffic,
};

use crate::device::{Mouse, MouseState, SOFTWARE_ID, Transport, onboard};

/// Largest sector the report reads. The description gives the size; this
/// keeps a garbled one from reading for minutes.
const MAX_SECTOR_SIZE: usize = 4096;
/// The first factory profile, read when the factory directory is
/// unreadable.
const FIRST_FACTORY_SECTOR: u16 = 0x0101;
/// Feature 0x0003 functions.
const GET_DEVICE_INFO: u8 = 0;
const GET_FIRMWARE_INFO: u8 = 1;
/// Where the unit id is in the device info reply: bytes 1 to 4.
const UNIT_ID: std::ops::Range<usize> = 1..5;
/// Where a firmware info reply's own data ends: type, name, version,
/// build, one byte, then the product id. The G305 X sends 4 more bytes,
/// the same for each firmware part, which might identify the unit.
const FIRMWARE_INFO_KEPT: usize = 11;
/// Bytes per directory entry; an entry starting 0xffff ends the list.
const DIRECTORY_ENTRY_SIZE: usize = 4;

/// A transport that keeps a copy of every report sent and received.
struct Recording<'a> {
    inner: &'a mut dyn Transport,
    traffic: Vec<Traffic>,
}

impl Transport for Recording<'_> {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        self.traffic.push(Traffic::Sent(report.to_vec()));
        self.inner.write(report)
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let report = self.inner.read(timeout)?;
        if let Some(report) = &report {
            self.traffic.push(Traffic::Received(report.clone()));
        }
        Ok(report)
    }
}

/// Reads everything a report holds from `mouse`. Never fails: whatever
/// cannot be read is noted in [`MouseReport::errors`].
pub(crate) fn make(mouse: &mut Mouse, transport: &mut dyn Transport) -> MouseReport {
    let mut t = Recording {
        inner: transport,
        traffic: Vec::new(),
    };
    let mut report = MouseReport {
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        os: std::env::consts::OS.to_owned(),
        connection: if mouse.device == hidpp::DIRECT_DEVICE {
            "cable".to_owned()
        } else {
            format!("receiver slot {}", mouse.device)
        },
        ..MouseReport::default()
    };
    let note = |report: &mut MouseReport, what: &str, e: &dyn std::fmt::Display| {
        report.errors.push(format!("{what}: {e}"));
    };

    match mouse.name(&mut t) {
        Ok(name) => report.name = Some(name),
        Err(e) => note(&mut report, "name", &e),
    }
    // The root feature's ping answers with the protocol version.
    match mouse.call_index(&mut t, 0, 1, &[0, 0, 0x5a]) {
        Ok(d) => report.protocol = Some((d[0], d[1])),
        Err(e) => note(&mut report, "protocol version", &e),
    }
    match features(mouse, &mut t) {
        Ok(list) => report.features = list,
        Err(e) => note(&mut report, "feature list", &e),
    }
    if mouse.has(&mut t, feature::DEVICE_INFO) {
        match identity(mouse, &mut t) {
            Ok(id) => report.identity = Some(id),
            Err(e) => note(&mut report, "device info", &e),
        }
    }

    match mouse.call(
        &mut t,
        feature::ONBOARD_PROFILES,
        onboard::GET_DESCRIPTION,
        &[],
    ) {
        Ok(d) => report.description = Some(d),
        Err(e) => note(&mut report, "profile memory", &e),
    }
    if let Ok(memory) = mouse.memory_description(&mut t) {
        report.summary.push((
            "memory".to_owned(),
            format!(
                "format {}, {} user profiles, {} factory, {} buttons, sectors of {} bytes",
                memory.format,
                memory.profile_count,
                memory.factory_count,
                memory.button_count,
                memory.sector_size
            ),
        ));
        report.supported = Some(
            cheese_core::profile::check_memory(memory.format, memory.sector_size)
                .map_err(|e| e.to_string()),
        );
        if memory.sector_size == 0 || memory.sector_size > MAX_SECTOR_SIZE {
            note(
                &mut report,
                "sectors",
                &format!("not read: a sector size of {}", memory.sector_size),
            );
        } else {
            report.sectors = sectors(mouse, &mut t, &memory);
        }
    }

    match mouse.read_state(&mut t) {
        Ok(state) => summarise(&state, &mut report.summary),
        Err(e) => note(&mut report, "reading as the app does", &e),
    }

    report.traffic = clean_traffic(mouse, t.traffic);
    report
}

/// The whole feature table, from feature 0x0001.
fn features(
    mouse: &mut Mouse,
    t: &mut dyn Transport,
) -> Result<Vec<FeatureEntry>, crate::device::DeviceError> {
    let count = mouse.call(t, feature::FEATURE_SET, 0, &[])?[0];
    let mut list = Vec::new();
    for index in 1..=count {
        let d = mouse.call(t, feature::FEATURE_SET, 1, &[index])?;
        list.push(FeatureEntry {
            index,
            id: u16::from_be_bytes([d[0], d[1]]),
            flags: d[2],
            version: d[3],
        });
    }
    Ok(list)
}

/// Model ids and firmware, from feature 0x0003. The unit id is not kept.
fn identity(
    mouse: &mut Mouse,
    t: &mut dyn Transport,
) -> Result<Identity, crate::device::DeviceError> {
    // Entity count, unit id (4), transports (2 BE), model ids (3 × 2 BE),
    // extended model id.
    let d = mouse.call(t, feature::DEVICE_INFO, GET_DEVICE_INFO, &[])?;
    let be = |at: usize| u16::from_be_bytes([d[at], d[at + 1]]);
    let mut id = Identity {
        transports: be(5),
        model_ids: [be(7), be(9), be(11)],
        extended_model_id: d[13],
        firmware: Vec::new(),
    };
    for entity in 0..d[0] {
        // Type, name (3 ASCII), major and minor (BCD), build (BE).
        let f = mouse.call(t, feature::DEVICE_INFO, GET_FIRMWARE_INFO, &[entity])?;
        let kind = f[0] & 0x0f;
        let firmware = if kind == 2 {
            Firmware {
                kind,
                name: String::new(),
                version: format!("{:02x}", f[1]),
            }
        } else {
            Firmware {
                kind,
                name: String::from_utf8_lossy(&f[1..4])
                    .trim_matches(char::from(0))
                    .to_owned(),
                version: format!("{:02x}.{:02x}.B{:02x}{:02x}", f[4], f[5], f[6], f[7]),
            }
        };
        id.firmware.push(firmware);
    }
    Ok(id)
}

/// Every profile sector: the directory, each user slot, the factory
/// directory and the factory profiles it lists.
fn sectors(
    mouse: &mut Mouse,
    t: &mut dyn Transport,
    memory: &crate::device::MemoryInfo,
) -> Vec<SectorDump> {
    let size = memory.sector_size;
    let mut read = |sector: u16, kind: SectorKind| SectorDump {
        sector,
        kind,
        bytes: mouse
            .read_sector(t, sector, size)
            .map_err(|e| e.to_string()),
    };
    let mut dumps = vec![read(DIRECTORY_SECTOR, SectorKind::Directory)];
    for sector in 1..=memory.profile_count as u16 {
        dumps.push(read(sector, SectorKind::User));
    }
    let rom = read(ROM_DIRECTORY_SECTOR, SectorKind::FactoryDirectory);
    let mut factory: Vec<u16> = rom
        .bytes
        .as_ref()
        .map(|bytes| parse_directory(bytes).iter().map(|e| e.sector).collect())
        .unwrap_or_default();
    factory.truncate(memory.factory_count.max(1));
    if factory.is_empty() {
        factory.push(FIRST_FACTORY_SECTOR);
    }
    // Past its last entry the G305 X's factory directory holds other data
    // (a battery curve, counters) which might differ between units.
    dumps.push(SectorDump {
        bytes: rom.bytes.map(|mut bytes| {
            bytes.truncate(directory_length(&bytes));
            bytes
        }),
        ..rom
    });
    for sector in factory {
        dumps.push(read(sector, SectorKind::Factory));
    }
    dumps
}

/// What the app shows for the mouse, as (subject, value) lines.
fn summarise(state: &MouseState, summary: &mut Vec<(String, String)>) {
    let mut add = |subject: &str, value: String| summary.push((subject.to_owned(), value));
    add(
        "battery",
        state
            .battery
            .map_or("unknown".to_owned(), |b| format!("{b} %")),
    );
    add(
        "dpi",
        state
            .dpi_ranges
            .as_ref()
            .map_or("not listed".to_owned(), |r| {
                format!("{}..{}", r.min(), r.max())
            }),
    );
    for (slot, rates) in &state.report_rates {
        add(
            &format!("rates {}", slot.label().to_lowercase()),
            format!("{rates:?}"),
        );
    }
    add(
        "lighting",
        state.lighting.map_or("none".to_owned(), |l| {
            format!("{:?}, slot {}", l.feature, l.slot)
        }),
    );
    add(
        "mode",
        if state.onboard_mode {
            "onboard".to_owned()
        } else {
            "host".to_owned()
        },
    );
    add("active sector", format!("{:#06x}", state.active_sector));
    for slot in &state.slots {
        let contents = if slot.profile.is_some() {
            "profile"
        } else {
            "empty"
        };
        let enabled = if slot.enabled { ", enabled" } else { "" };
        add(
            &format!("slot {}", slot.sector),
            format!("{contents}{enabled}"),
        );
    }
    for (sector, _) in &state.factory {
        add("factory profile", format!("{sector:#06x}"));
    }
}

/// The length of a directory's entries, with the entry that ends them.
fn directory_length(bytes: &[u8]) -> usize {
    bytes
        .chunks(DIRECTORY_ENTRY_SIZE)
        .position(|entry| entry.starts_with(&[0xff, 0xff]))
        .map_or(bytes.len(), |i| (i + 1) * DIRECTORY_ENTRY_SIZE)
        .min(bytes.len())
}

/// The traffic without the memory reads (their contents are in the sector
/// dumps), with the unit id in the device info reply and the end of each
/// firmware info reply zeroed.
fn clean_traffic(mouse: &Mouse, traffic: Vec<Traffic>) -> Vec<Traffic> {
    let ours = |function: u8| (function << 4) | SOFTWARE_ID;
    let onboard = mouse.feature_index(feature::ONBOARD_PROFILES);
    let info = mouse.feature_index(feature::DEVICE_INFO);
    let is_memory_read = |r: &[u8]| {
        r.len() > 3
            && r[0] == hidpp::REPORT_LONG
            && Some(r[2]) == onboard
            && r[3] == ours(onboard::MEMORY_READ)
    };
    traffic
        .into_iter()
        .filter(|t| match t {
            Traffic::Sent(r) | Traffic::Received(r) => !is_memory_read(r),
        })
        .map(|t| match t {
            Traffic::Received(mut r)
                if r.len() >= 4 + UNIT_ID.end
                    && r[0] == hidpp::REPORT_LONG
                    && Some(r[2]) == info
                    && r[3] == ours(GET_DEVICE_INFO) =>
            {
                let params = &mut r[4..];
                params[UNIT_ID].fill(0);
                Traffic::Received(r)
            }
            Traffic::Received(mut r)
                if r.len() > 4 + FIRMWARE_INFO_KEPT
                    && r[0] == hidpp::REPORT_LONG
                    && Some(r[2]) == info
                    && r[3] == ours(GET_FIRMWARE_INFO) =>
            {
                r[4 + FIRMWARE_INFO_KEPT..].fill(0);
                Traffic::Received(r)
            }
            other => other,
        })
        .collect()
}
