//! Talking to one mouse: HID++ requests over a [`Transport`], reading the
//! whole onboard-profile state and writing profiles back.
//!
//! Mice differ in which features they have. Each capability is read with
//! the newer feature when the mouse has it and the older one otherwise
//! (battery 0x1004 / 0x1000 / 0x1001, DPI list 0x2202 / 0x2201, report
//! rates 0x8061 / 0x8060, lighting 0x8071 / 0x8070); a new mouse with yet
//! another feature gets another branch in the matching function here.
//!
//! Everything here blocks; it runs on the `mouse-io` thread only.

use std::collections::HashMap;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use cheese_core::dpi::DpiRanges;
use cheese_core::hidpp::{self, Reply, Request, feature};
use cheese_core::profile::{
    self, DIRECTORY_SECTOR, Effects, LIGHT_SLOTS, Light, LightingFeature, Profile,
    ROM_DIRECTORY_SECTOR, RateSlot, parse_directory, sector_crc_ok,
};

/// How long to wait for a device's answer. A sleeping wireless mouse needs
/// up to about a second to wake; empty receiver slots and unknown requests
/// are answered at once with an error, so the wait costs nothing there.
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
/// The pauses before sending a rejected request again. Linux reports a USB
/// device that turns a request down as a broken pipe; a rescan by hand has
/// then been seen to work, so the refusal passes.
const SEND_RETRY_PAUSES: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
];
/// Software id this app puts in its requests (the kernel driver uses 1).
pub(crate) const SOFTWARE_ID: u8 = 0x0b;
/// Bytes per memory read or write request of the onboard-profiles feature.
const MEMORY_CHUNK: usize = 16;
/// Receiver slots a mouse can be paired to.
const RECEIVER_SLOTS: std::ops::RangeInclusive<u8> = 1..=6;

/// Functions of the button-spy feature (0x8110).
mod spy {
    pub const START: u8 = 1;
    pub const STOP: u8 = 2;
}

/// Functions of the onboard-profiles feature (0x8100).
pub(crate) mod onboard {
    pub const GET_DESCRIPTION: u8 = 0;
    pub const SET_MODE: u8 = 1;
    pub const GET_MODE: u8 = 2;
    pub const SET_CURRENT_PROFILE: u8 = 3;
    pub const GET_CURRENT_PROFILE: u8 = 4;
    pub const MEMORY_READ: u8 = 5;
    pub const MEMORY_WRITE_START: u8 = 6;
    pub const MEMORY_WRITE: u8 = 7;
    pub const MEMORY_WRITE_END: u8 = 8;
    /// Mode in which the mouse runs from its stored profiles.
    pub const MODE_ONBOARD: u8 = 1;
}

/// A HID++ interface: a receiver, or a mouse on a cable.
pub trait Transport: Send {
    /// Sends one report (first byte is the report id).
    fn write(&mut self, report: &[u8]) -> io::Result<()>;
    /// Waits up to `timeout` for the next report. `Ok(None)` on timeout.
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>>;
}

/// An opened HID++ interface, as found by the platform or made by a test.
pub struct Node {
    /// Where it is, for messages (`/dev/hidraw2`, or the product name on macOS).
    pub label: String,
    pub transport: Box<dyn Transport>,
}

/// What went wrong talking to the mouse.
#[derive(Debug)]
pub enum DeviceError {
    Io(io::Error),
    Timeout,
    Hidpp(u8),
    MissingFeature(u16),
    Unsupported(String),
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Timeout => write!(
                f,
                "the mouse did not answer; move it to wake it up and try again"
            ),
            Self::Hidpp(code) => write!(f, "the mouse refused: {}", hidpp::error_text(*code)),
            Self::MissingFeature(id) => {
                write!(f, "the mouse has no feature 0x{id:04x}")
            }
            Self::Unsupported(text) => write!(f, "{text}"),
        }
    }
}

impl From<io::Error> for DeviceError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

type Result<T> = std::result::Result<T, DeviceError>;

/// Sends one report, trying again after a pause while it is rejected with
/// a broken pipe. A rejected report never reached the mouse, so sending it
/// again repeats nothing.
fn send(transport: &mut dyn Transport, report: &[u8]) -> io::Result<()> {
    let mut pauses = SEND_RETRY_PAUSES.iter();
    loop {
        let Err(e) = transport.write(report) else {
            return Ok(());
        };
        match pauses.next() {
            Some(&pause) if e.kind() == io::ErrorKind::BrokenPipe => thread::sleep(pause),
            _ => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("sending a request failed: {e}"),
                ));
            }
        }
    }
}

/// Sends `request` and waits for its answer, skipping unrelated reports.
fn exchange(
    transport: &mut dyn Transport,
    request: &Request,
    timeout: Duration,
) -> Result<Vec<u8>> {
    send(transport, &request.to_report())?;
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(DeviceError::Timeout);
        }
        let Some(report) = transport.read(left)? else {
            return Err(DeviceError::Timeout);
        };
        match request.match_reply(&report) {
            Some(Reply::Data(mut data)) => {
                // Short replies are padded, so callers can index any of the
                // 16 parameter bytes.
                data.resize(hidpp::PARAMS_LEN, 0);
                return Ok(data);
            }
            Some(Reply::Error(code)) => return Err(DeviceError::Hidpp(code)),
            None => {}
        }
    }
}

/// A mouse at one device index of a [`Node`], with its feature table.
pub struct Mouse {
    pub device: u8,
    features: HashMap<u16, u8>,
}

impl Mouse {
    /// Looks for a HID++ 2.0 device with onboard profiles at `device`.
    /// `Ok(None)` when nothing usable answers there.
    pub fn probe(transport: &mut dyn Transport, device: u8) -> Result<Option<Self>> {
        let ping = Request {
            device,
            feature_index: 0,
            function: 1,
            software_id: SOFTWARE_ID,
            params: vec![0, 0, 0x5a],
        };
        match exchange(transport, &ping, REPLY_TIMEOUT) {
            Ok(data) if data[0] >= 2 => {}
            // HID++ 1.0 devices, empty slots, nothing there.
            Ok(_) | Err(DeviceError::Hidpp(_) | DeviceError::Timeout) => return Ok(None),
            Err(e) => return Err(e),
        }
        let mut mouse = Self {
            device,
            features: HashMap::new(),
        };
        mouse.features.insert(feature::ROOT, 0);
        if mouse
            .find_feature(transport, feature::ONBOARD_PROFILES)?
            .is_none()
        {
            return Ok(None);
        }
        Ok(Some(mouse))
    }

    /// Finds every mouse with onboard profiles behind `transport`: the
    /// device itself when it is on a cable, else each receiver slot.
    pub fn find_all(transport: &mut dyn Transport) -> Result<Vec<Self>> {
        if let Some(mouse) = Self::probe(transport, hidpp::DIRECT_DEVICE)? {
            return Ok(vec![mouse]);
        }
        let mut found = Vec::new();
        for slot in RECEIVER_SLOTS {
            if let Some(mouse) = Self::probe(transport, slot)? {
                found.push(mouse);
            }
        }
        Ok(found)
    }

    pub(crate) fn find_feature(
        &mut self,
        transport: &mut dyn Transport,
        id: u16,
    ) -> Result<Option<u8>> {
        if let Some(&index) = self.features.get(&id) {
            return Ok(Some(index));
        }
        let data = self.call_index(transport, 0, 0, &id.to_be_bytes())?;
        let index = (data[0] != 0).then_some(data[0]);
        if let Some(index) = index {
            self.features.insert(id, index);
        }
        Ok(index)
    }

    pub(crate) fn call_index(
        &self,
        transport: &mut dyn Transport,
        feature_index: u8,
        function: u8,
        params: &[u8],
    ) -> Result<Vec<u8>> {
        let request = Request {
            device: self.device,
            feature_index,
            function,
            software_id: SOFTWARE_ID,
            params: params.to_vec(),
        };
        exchange(transport, &request, REPLY_TIMEOUT)
    }

    /// Calls `function` of feature `id`.
    pub(crate) fn call(
        &mut self,
        transport: &mut dyn Transport,
        id: u16,
        function: u8,
        params: &[u8],
    ) -> Result<Vec<u8>> {
        let index = self
            .find_feature(transport, id)?
            .ok_or(DeviceError::MissingFeature(id))?;
        self.call_index(transport, index, function, params)
    }

    /// The device's name ("G305"), from feature 0x0005.
    pub fn name(&mut self, transport: &mut dyn Transport) -> Result<String> {
        let length = usize::from(self.call(transport, feature::DEVICE_NAME, 0, &[])?[0]);
        let mut name = Vec::new();
        while name.len() < length {
            let chunk = self.call(transport, feature::DEVICE_NAME, 1, &[name.len() as u8])?;
            if chunk.is_empty() {
                break;
            }
            name.extend_from_slice(&chunk);
        }
        name.truncate(length);
        Ok(String::from_utf8_lossy(&name).trim().to_owned())
    }

    /// The index of feature `id`, if it has been looked up already.
    pub(crate) fn feature_index(&self, id: u16) -> Option<u8> {
        self.features.get(&id).copied()
    }

    pub(crate) fn has(&mut self, transport: &mut dyn Transport, id: u16) -> bool {
        matches!(self.find_feature(transport, id), Ok(Some(_)))
    }

    fn battery_percent(&mut self, transport: &mut dyn Transport) -> Option<u8> {
        // Unified battery (function 1) and the older battery status
        // (function 0) both start with the charge in percent.
        let percent = if self.has(transport, feature::UNIFIED_BATTERY) {
            self.call(transport, feature::UNIFIED_BATTERY, 1, &[])
                .ok()?[0]
        } else if self.has(transport, feature::BATTERY_STATUS) {
            self.call(transport, feature::BATTERY_STATUS, 0, &[]).ok()?[0]
        } else {
            // Battery voltage (function 0): millivolts big-endian, then flags.
            let data = self
                .call(transport, feature::BATTERY_VOLTAGE, 0, &[])
                .ok()?;
            hidpp::battery_percent_from_millivolts(u16::from_be_bytes([data[0], data[1]]))
        };
        (1..=100).contains(&percent).then_some(percent)
    }

    /// The light worth editing in profiles of `format`, if any.
    fn light(&mut self, transport: &mut dyn Transport, format: u8) -> Option<Light> {
        if self.has(transport, feature::RGB_EFFECTS) {
            // Function 0 with (0xff, 0xff) describes the device: the zone
            // count is byte 2.
            let zones = self
                .call(transport, feature::RGB_EFFECTS, 0, &[0xff, 0xff, 0])
                .ok()
                .map(|d| d[2]);
            let slot = profile::rgb_light_slot(format, zones)?;
            let effects = self
                .rgb_effect_ids(transport, 0)
                .map_or(LightingFeature::Rgb.default_effects(), Effects::from_ids);
            return Some(Light {
                feature: LightingFeature::Rgb,
                slot,
                effects,
            });
        }
        if !self.has(transport, feature::COLOR_LED_EFFECTS) {
            return None;
        }
        // Zone n's effect is profile light slot n, as libratbag has it.
        // Only a logo zone counts: the G305 has the feature for its DPI
        // indicator alone.
        let zones = self
            .call(transport, feature::COLOR_LED_EFFECTS, 0, &[])
            .ok()?[0];
        (0..zones.min(LIGHT_SLOTS as u8)).find_map(|zone| {
            // Zone info: zone, location (BE), effect count, persistence.
            let info = self
                .call(transport, feature::COLOR_LED_EFFECTS, 1, &[zone, 0xff, 0])
                .ok()?;
            (u16::from_be_bytes([info[1], info[2]]) == feature::LED_LOCATION_LOGO).then_some(
                Light {
                    feature: LightingFeature::ColourLed,
                    slot: usize::from(zone),
                    effects: LightingFeature::ColourLed.default_effects(),
                },
            )
        })
    }

    /// The effect ids feature 0x8071 lists for `zone`; `None` when the
    /// mouse does not answer. Function 0 with (zone, 0xff) gives the zone's
    /// effect count at byte 4, with (zone, n) effect n's id at bytes 2–3.
    fn rgb_effect_ids(&mut self, transport: &mut dyn Transport, zone: u8) -> Option<Vec<u16>> {
        let info = self
            .call(transport, feature::RGB_EFFECTS, 0, &[zone, 0xff, 0])
            .ok()?;
        (0..info[4])
            .map(|n| {
                self.call(transport, feature::RGB_EFFECTS, 0, &[zone, n, 0])
                    .ok()
                    .map(|d| u16::from_be_bytes([d[2], d[3]]))
            })
            .collect()
    }

    fn dpi_ranges(&mut self, transport: &mut dyn Transport) -> Option<DpiRanges> {
        if !self.has(transport, feature::EXTENDED_ADJUSTABLE_DPI) {
            // Older mice: one reply echoing the sensor, then the list.
            let data = self
                .call(transport, feature::ADJUSTABLE_DPI, 1, &[0])
                .ok()?;
            return DpiRanges::parse(&data[1..]);
        }
        let mut stream = Vec::new();
        // Each page echoes sensor, direction and page, then 13 bytes of list.
        for page in 0..16u8 {
            let data = self
                .call(
                    transport,
                    feature::EXTENDED_ADJUSTABLE_DPI,
                    2,
                    &[0, 0, page],
                )
                .ok()?;
            stream.extend_from_slice(data.get(3..).unwrap_or_default());
            // Values cross page boundaries, so look for the 0 that ends the
            // list in the joined stream.
            if stream.as_chunks::<2>().0.contains(&[0, 0]) {
                break;
            }
        }
        DpiRanges::parse(&stream)
    }

    /// The report rates (Hz) the mouse offers for each rate a profile
    /// stores: wireless and wired with 0x8061, a single one with 0x8060.
    fn report_rates(&mut self, transport: &mut dyn Transport) -> Vec<(RateSlot, Vec<u32>)> {
        if self.has(transport, feature::EXTENDED_REPORT_RATE) {
            // Connection type 1 is Lightspeed, 0 a cable.
            let mut list = |connection: u8| {
                self.call(transport, feature::EXTENDED_REPORT_RATE, 0, &[connection])
                    .map(|data| profile::rates_from_8061_mask(data[1]))
                    .unwrap_or_default()
            };
            let wireless = list(1);
            let wired = list(0);
            vec![(RateSlot::Wireless, wireless), (RateSlot::Wired, wired)]
        } else {
            let rates = self
                .call(transport, feature::REPORT_RATE, 0, &[])
                .map(|data| profile::rates_from_8060_mask(data[0]))
                .unwrap_or_default();
            vec![(RateSlot::Single, rates)]
        }
    }

    pub(crate) fn read_sector(
        &mut self,
        transport: &mut dyn Transport,
        sector: u16,
        size: usize,
    ) -> Result<Vec<u8>> {
        let mut data = vec![0u8; size];
        let mut at = 0;
        while at < size {
            // The last read is moved back so it does not run past the
            // sector: the mouse refuses reads that would.
            let start = at.min(size.saturating_sub(MEMORY_CHUNK));
            let mut params = sector.to_be_bytes().to_vec();
            params.extend_from_slice(&(start as u16).to_be_bytes());
            let chunk = self.call(
                transport,
                feature::ONBOARD_PROFILES,
                onboard::MEMORY_READ,
                &params,
            )?;
            let n = MEMORY_CHUNK.min(size - start).min(chunk.len());
            data[start..start + n].copy_from_slice(&chunk[..n]);
            at = start + MEMORY_CHUNK;
        }
        Ok(data)
    }

    fn write_sector(
        &mut self,
        transport: &mut dyn Transport,
        sector: u16,
        data: &[u8],
    ) -> Result<()> {
        let mut params = sector.to_be_bytes().to_vec();
        params.extend_from_slice(&0u16.to_be_bytes());
        params.extend_from_slice(&(data.len() as u16).to_be_bytes());
        self.call(
            transport,
            feature::ONBOARD_PROFILES,
            onboard::MEMORY_WRITE_START,
            &params,
        )?;
        for chunk in data.chunks(MEMORY_CHUNK) {
            let mut padded = chunk.to_vec();
            padded.resize(MEMORY_CHUNK, 0);
            self.call(
                transport,
                feature::ONBOARD_PROFILES,
                onboard::MEMORY_WRITE,
                &padded,
            )?;
        }
        self.call(
            transport,
            feature::ONBOARD_PROFILES,
            onboard::MEMORY_WRITE_END,
            &[],
        )?;
        Ok(())
    }

    /// The profile memory, if this app can edit profiles in its format.
    fn memory_info(&mut self, transport: &mut dyn Transport) -> Result<MemoryInfo> {
        let memory = self.memory_description(transport)?;
        profile::check_memory(memory.format, memory.sector_size)
            .map_err(|e| DeviceError::Unsupported(e.to_string()))?;
        Ok(memory)
    }

    /// The profile memory as the mouse describes it, whatever its format.
    pub(crate) fn memory_description(
        &mut self,
        transport: &mut dyn Transport,
    ) -> Result<MemoryInfo> {
        let d = self.call(
            transport,
            feature::ONBOARD_PROFILES,
            onboard::GET_DESCRIPTION,
            &[],
        )?;
        Ok(MemoryInfo {
            format: d[1],
            profile_count: usize::from(d[3]),
            factory_count: usize::from(d[4]),
            button_count: usize::from(d[5]).min(profile::MAX_BUTTONS),
            sector_size: usize::from(u16::from_be_bytes([d[7], d[8]])),
        })
    }

    /// The user profile slots, sectors 1 to `profile_count`. A slot is
    /// empty when the directory does not list it or its CRC is wrong.
    fn read_slots(
        &mut self,
        transport: &mut dyn Transport,
        memory: &MemoryInfo,
    ) -> Result<Vec<Slot>> {
        let directory_bytes = self.read_sector(transport, DIRECTORY_SECTOR, memory.sector_size)?;
        let directory = if sector_crc_ok(&directory_bytes) {
            parse_directory(&directory_bytes)
        } else {
            Vec::new()
        };
        let mut slots = Vec::new();
        for sector in 1..=memory.profile_count as u16 {
            let entry = directory.iter().find(|e| e.sector == sector);
            let profile = match entry {
                Some(_) => {
                    let bytes = self.read_sector(transport, sector, memory.sector_size)?;
                    sector_crc_ok(&bytes)
                        .then(|| Profile::from_sector(memory.format, &bytes).ok())
                        .flatten()
                }
                None => None,
            };
            slots.push(Slot {
                sector,
                enabled: entry.is_some_and(|e| e.enabled),
                profile,
            });
        }
        Ok(slots)
    }

    /// The read-only factory profiles, as the factory directory lists them
    /// (they carry no CRC).
    fn read_factory(
        &mut self,
        transport: &mut dyn Transport,
        memory: &MemoryInfo,
    ) -> Result<Vec<(u16, Profile)>> {
        let directory = self.read_sector(transport, ROM_DIRECTORY_SECTOR, memory.sector_size)?;
        let mut factory = Vec::new();
        for entry in parse_directory(&directory)
            .iter()
            .take(memory.factory_count.max(1))
        {
            let bytes = self.read_sector(transport, entry.sector, memory.sector_size)?;
            if let Ok(p) = Profile::from_sector(memory.format, &bytes) {
                factory.push((entry.sector, p));
            }
        }
        if factory.is_empty() {
            return Err(DeviceError::Unsupported(
                "the mouse's factory profile could not be read".to_owned(),
            ));
        }
        Ok(factory)
    }

    /// Reads everything the editor shows.
    pub fn read_state(&mut self, transport: &mut dyn Transport) -> Result<MouseState> {
        let name = self
            .name(transport)
            .unwrap_or_else(|_| "Logitech mouse".to_owned());
        let memory = self.memory_info(transport)?;
        let light = self.light(transport, memory.format);
        let mode = self.call(transport, feature::ONBOARD_PROFILES, onboard::GET_MODE, &[])?[0];
        let current = self.call(
            transport,
            feature::ONBOARD_PROFILES,
            onboard::GET_CURRENT_PROFILE,
            &[],
        )?;
        Ok(MouseState {
            name,
            battery: self.battery_percent(transport),
            onboard_mode: mode == onboard::MODE_ONBOARD,
            active_sector: u16::from_be_bytes([current[0], current[1]]),
            slots: self.read_slots(transport, &memory)?,
            factory: self.read_factory(transport, &memory)?,
            dpi_ranges: self.dpi_ranges(transport),
            report_rates: self.report_rates(transport),
            lighting: light,
            memory,
        })
    }

    /// Writes `profiles` (sector, contents with CRC), then `directory`, then
    /// makes the mouse run from `then_use`. Selecting the profile again also
    /// makes the mouse load the changes, which it otherwise does only when
    /// it switches profiles.
    pub fn save(
        &mut self,
        transport: &mut dyn Transport,
        profiles: &[(u16, Vec<u8>)],
        directory: &[u8],
        then_use: u16,
    ) -> Result<()> {
        for (sector, bytes) in profiles {
            self.write_sector(transport, *sector, bytes)?;
        }
        self.write_sector(transport, DIRECTORY_SECTOR, directory)?;
        self.activate(transport, then_use)
    }

    /// Starts reporting button presses (feature 0x8110). While it runs the
    /// mouse may keep the presses from the computer, so it must be stopped
    /// again with [`Mouse::stop_spy`].
    pub fn start_spy(&mut self, transport: &mut dyn Transport) -> Result<()> {
        self.call(transport, feature::BUTTON_SPY, spy::START, &[])?;
        Ok(())
    }

    pub fn stop_spy(&mut self, transport: &mut dyn Transport) -> Result<()> {
        self.call(transport, feature::BUTTON_SPY, spy::STOP, &[])?;
        Ok(())
    }

    /// Waits up to `timeout` for a button-spy event; returns the buttons
    /// (0-based) held down after it, or `None` when none came.
    pub fn next_spy_event(
        &mut self,
        transport: &mut dyn Transport,
        timeout: Duration,
        button_count: usize,
    ) -> Result<Option<Vec<usize>>> {
        let index = self
            .find_feature(transport, feature::BUTTON_SPY)?
            .ok_or(DeviceError::MissingFeature(feature::BUTTON_SPY))?;
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let Some(report) = transport.read(left)? else {
                return Ok(None);
            };
            // Events are notifications: function 0, software id 0.
            if report.len() >= 6
                && report[0] == hidpp::REPORT_LONG
                && report[1] == self.device
                && report[2] == index
                && report[3] == 0
            {
                return Ok(Some(hidpp::spy_buttons(&report[4..], button_count)));
            }
            if left.is_zero() {
                return Ok(None);
            }
        }
    }

    /// Makes the mouse run from its stored profiles, starting with `sector`.
    pub fn activate(&mut self, transport: &mut dyn Transport, sector: u16) -> Result<()> {
        let mode = self.call(transport, feature::ONBOARD_PROFILES, onboard::GET_MODE, &[])?[0];
        if mode != onboard::MODE_ONBOARD {
            self.call(
                transport,
                feature::ONBOARD_PROFILES,
                onboard::SET_MODE,
                &[onboard::MODE_ONBOARD],
            )?;
        }
        self.call(
            transport,
            feature::ONBOARD_PROFILES,
            onboard::SET_CURRENT_PROFILE,
            &sector.to_be_bytes(),
        )?;
        Ok(())
    }
}

/// The mouse's profile memory, from the 0x8100 description.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Profile format id; see `cheese_core::profile::check_memory`.
    pub format: u8,
    /// User profile slots (sectors 1 to `profile_count`).
    pub profile_count: usize,
    /// Read-only factory profiles.
    pub factory_count: usize,
    /// Buttons the mouse has, in binding order.
    pub button_count: usize,
    pub sector_size: usize,
}

/// One user profile slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub sector: u16,
    /// Listed as enabled in the directory: profile switching visits it.
    pub enabled: bool,
    /// `None` when the slot is empty or its contents are damaged.
    pub profile: Option<Profile>,
}

/// Everything read from a mouse.
#[derive(Clone, Debug)]
pub struct MouseState {
    pub name: String,
    pub battery: Option<u8>,
    pub memory: MemoryInfo,
    /// The light the editor offers; `None` when the mouse has none worth
    /// editing (only a DPI indicator) or where its profiles keep it is not
    /// known. Profiles then keep their lighting as read.
    pub lighting: Option<Light>,
    /// False when software controls the mouse instead of its profiles.
    pub onboard_mode: bool,
    /// Sector of the profile the mouse runs from now.
    pub active_sector: u16,
    pub slots: Vec<Slot>,
    /// The read-only factory profiles: (sector, profile).
    pub factory: Vec<(u16, Profile)>,
    /// `None` when the mouse does not list its DPI values.
    pub dpi_ranges: Option<DpiRanges>,
    /// The report rates in Hz offered for each rate a profile stores
    /// (wireless and wired, or a single one on older mice).
    pub report_rates: Vec<(RateSlot, Vec<u32>)>,
}
