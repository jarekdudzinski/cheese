//! Onboard profiles (feature 0x8100): the profile sector layouts, button
//! bindings, the profile directory and the sector checksum.
//!
//! A [`Profile`] keeps the whole sector and changes only the bytes of the
//! fields it understands, so everything else (lift-off distance, G-shift
//! bindings, power settings, fields added by newer firmware) is written back
//! exactly as it was read.
//!
//! Two layouts share the sector size, the name, the lighting block and the
//! CRC. Offsets in bytes:
//!
//! | field | formats 1–5 (G305, G703, G502 X) | formats 6–7 (G305 X, G Pro X Superlight 2) |
//! |---|---|---|
//! | report rate | 0: interval in ms | 0: Lightspeed, 1: USB (0x8061 codes) |
//! | default DPI step | 1 | 2 |
//! | DPI-shift step | 2 | 3 |
//! | DPI steps | 3: 5 × LE u16 | 4: 5 × (X LE u16, Y LE u16, lift-off) |
//! | power timeouts | 28, 30 | 44, 46 |
//! | buttons | 32: 16 × 4 | 48: 16 × 4 |
//! | G-shift buttons | 96: 16 × 4 | 112: 12 × 4 |
//! | name | 160: 48, UTF-16LE, all 0xff when unnamed | same |
//! | lighting | 208: 2 lights × 11, then their 2 alternate effects | same |
//! | CRC (BE) | size − 2 | same |
//!
//! Format 7 adds a "BHOP" timeout at 37. Formats 1–5 are libratbag's
//! original layout, which it uses for every format it knows (4 is named
//! after the G915, 5 after the G502 X); 6–7 come from libratbag PR #1676.
//! Formats 1–3 and 7 match the factory profiles of the G305 and G305 X byte
//! for byte; 4 and 5 are untried here. The per-format offsets live in one
//! table, `LAYOUTS`.

use std::fmt;

/// The sector size every known layout is laid out for.
pub const PROFILE_SIZE: usize = 255;
/// Number of DPI steps in a profile.
pub const DPI_STEPS: usize = 5;
/// Number of button bindings in a profile (a mouse uses its first few).
pub const MAX_BUTTONS: usize = 16;
/// Longest profile name, in UTF-16 code units.
pub const NAME_UNITS: usize = 24;

// Fields at the same place in every known layout.
const OFFSET_NAME: usize = 160;
const NAME_BYTES: usize = NAME_UNITS * 2;
/// The first light's effect; the second light follows, then the two
/// "alternate" effects, all in 11-byte blocks.
const OFFSET_LIGHTING: usize = 208;
/// Lights a profile stores an effect for.
pub const LIGHT_SLOTS: usize = 2;
const LIGHTING_SIZE: usize = 11;
/// Bytes per button binding.
const BINDING_SIZE: usize = 4;

/// How a layout stores a report rate (one byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RateEncoding {
    /// The interval in milliseconds: 1 = 1000 Hz up to 8 = 125 Hz.
    IntervalMs,
    /// A 0x8061 code: 0 = 125 Hz, doubling up to 6 = 8000 Hz.
    Code8061,
}

/// How a layout stores one DPI step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DpiEncoding {
    /// One LE u16 for both axes.
    Single,
    /// X and Y as LE u16, then a lift-off distance byte.
    XyLod,
}

impl DpiEncoding {
    fn size(self) -> usize {
        match self {
            Self::Single => 2,
            Self::XyLod => 5,
        }
    }
}

/// Where the fields of one profile format are. Supporting another format
/// means adding an entry to [`LAYOUTS`] (and a test with a real sector).
#[derive(Debug, PartialEq, Eq)]
struct Layout {
    /// The format ids (from the 0x8100 description) laid out this way.
    formats: &'static [u8],
    /// Each report rate the profile stores, with its offset.
    rates: &'static [(RateSlot, usize)],
    rate_encoding: RateEncoding,
    default_dpi: usize,
    shift_dpi: usize,
    /// Offset of the first of the [`DPI_STEPS`] steps.
    dpi: usize,
    dpi_encoding: DpiEncoding,
    /// Offset of the first of the [`MAX_BUTTONS`] bindings.
    buttons: usize,
}

/// Every known layout. Classic is libratbag's original layout (verified on
/// the G305 in format 3); extended is from libratbag PR #1676 (verified on
/// the G305 X in format 7).
static LAYOUTS: [Layout; 2] = [
    Layout {
        formats: &[1, 2, 3, 4, 5],
        rates: &[(RateSlot::Single, 0)],
        rate_encoding: RateEncoding::IntervalMs,
        default_dpi: 1,
        shift_dpi: 2,
        dpi: 3,
        dpi_encoding: DpiEncoding::Single,
        buttons: 32,
    },
    Layout {
        formats: &[6, 7],
        rates: &[(RateSlot::Wireless, 0), (RateSlot::Wired, 1)],
        rate_encoding: RateEncoding::Code8061,
        default_dpi: 2,
        shift_dpi: 3,
        dpi: 4,
        dpi_encoding: DpiEncoding::XyLod,
        buttons: 48,
    },
];

fn layout_for(format: u8) -> Option<&'static Layout> {
    LAYOUTS.iter().find(|l| l.formats.contains(&format))
}

/// Whether profiles of `format` in sectors of `sector_size` bytes can be
/// edited; the error says why not.
pub fn check_memory(format: u8, sector_size: usize) -> Result<(), ProfileError> {
    if layout_for(format).is_none() {
        return Err(ProfileError::UnsupportedFormat(format));
    }
    if sector_size != PROFILE_SIZE {
        return Err(ProfileError::WrongSize {
            expected: PROFILE_SIZE,
            found: sector_size,
        });
    }
    Ok(())
}

/// Sector of the user profile directory.
pub const DIRECTORY_SECTOR: u16 = 0x0000;
/// Sector of the factory (read-only) profile directory.
pub const ROM_DIRECTORY_SECTOR: u16 = 0x0100;
/// Directory entries are 4 bytes; an entry starting 0xffff ends the list.
const DIRECTORY_ENTRY_SIZE: usize = 4;

/// CRC-CCITT (polynomial 0x1021, start 0xffff) the mouse checks over a user
/// sector, excluding its last two bytes where the CRC is stored.
fn crc_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// Whether the CRC at the end of `sector` matches its contents.
pub fn sector_crc_ok(sector: &[u8]) -> bool {
    let Some(body_len) = sector.len().checked_sub(2) else {
        return false;
    };
    let stored = u16::from_be_bytes([sector[body_len], sector[body_len + 1]]);
    crc_ccitt(&sector[..body_len]) == stored
}

/// Writes the CRC into the last two bytes of `sector`.
pub fn seal_sector(sector: &mut [u8]) {
    if let Some(body_len) = sector.len().checked_sub(2) {
        let crc = crc_ccitt(&sector[..body_len]);
        sector[body_len..].copy_from_slice(&crc.to_be_bytes());
    }
}

/// Why a sector could not be read as a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileError {
    UnsupportedFormat(u8),
    WrongSize { expected: usize, found: usize },
}

impl fmt::Display for ProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(format) => write!(
                f,
                "this mouse stores its profiles in format {format}, which this app cannot edit yet"
            ),
            Self::WrongSize { expected, found } => write!(
                f,
                "a profile should be {expected} bytes, but the mouse uses {found}-byte sectors"
            ),
        }
    }
}

impl std::error::Error for ProfileError {}

/// One DPI step of a profile. A step whose value is 0 is switched off: the
/// DPI button skips it (the G305's factory profile has its fifth step off).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpiStep {
    pub x: u16,
    /// Equal to `x` in formats 1–3, which store one value.
    pub y: u16,
    /// Lift-off distance (formats 6–7); 0 leaves it to the mouse. Kept as
    /// read.
    pub lod: u8,
}

impl DpiStep {
    /// Whether the DPI button cycles through this step.
    pub fn is_on(&self) -> bool {
        self.x != 0
    }
}

/// Which report rate of a profile: formats 6–7 keep one for the receiver
/// and one for the cable, formats 1–3 a single one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateSlot {
    Wireless,
    Wired,
    Single,
}

impl RateSlot {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wireless => "Wireless",
            Self::Wired => "USB cable",
            Self::Single => "Report rate",
        }
    }
}

/// Report rates in Hz from a 0x8061 "report rate list" mask: bit n is
/// 125 × 2ⁿ Hz, up to 8000 Hz.
pub fn rates_from_8061_mask(mask: u8) -> Vec<u32> {
    (0..=6)
        .filter(|bit| mask & (1 << bit) != 0)
        .map(|bit| 125 << bit)
        .collect()
}

/// Report rates in Hz from a 0x8060 "report rate list" mask: bit n is an
/// interval of n + 1 ms. Intervals that give no whole number of Hz are left
/// out, as a profile could not store them reliably. Fastest first.
pub fn rates_from_8060_mask(mask: u8) -> Vec<u32> {
    (0..8u32)
        .filter(|bit| mask & (1 << bit) != 0 && 1000 % (bit + 1) == 0)
        .map(|bit| 1000 / (bit + 1))
        .collect()
}

/// One profile sector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    layout: &'static Layout,
    bytes: Vec<u8>,
}

impl Profile {
    /// Reads a profile sector. `format` is the profile format the device
    /// reports. The CRC is not checked here; see [`sector_crc_ok`].
    pub fn from_sector(format: u8, sector: &[u8]) -> Result<Self, ProfileError> {
        check_memory(format, sector.len())?;
        Ok(Self {
            layout: layout_for(format).expect("check_memory accepted the format"),
            bytes: sector.to_vec(),
        })
    }

    /// The sector to write, with its CRC.
    pub fn to_sector(&self) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        seal_sector(&mut bytes);
        bytes
    }

    /// The report rates this profile stores.
    pub fn rate_slots(&self) -> impl Iterator<Item = RateSlot> {
        self.layout.rates.iter().map(|&(slot, _)| slot)
    }

    fn rate_offset(&self, slot: RateSlot) -> Option<usize> {
        self.layout
            .rates
            .iter()
            .find(|&&(s, _)| s == slot)
            .map(|&(_, at)| at)
    }

    /// Report rate in Hz; `None` for a slot this layout does not have or a
    /// stored value that means nothing.
    pub fn report_rate_hz(&self, slot: RateSlot) -> Option<u32> {
        let value = self.bytes[self.rate_offset(slot)?];
        match self.layout.rate_encoding {
            RateEncoding::IntervalMs => (1..=8).contains(&value).then(|| 1000 / u32::from(value)),
            RateEncoding::Code8061 => (value <= 6).then(|| 125 << value),
        }
    }

    /// Sets a report rate. Returns false, changing nothing, when the slot
    /// does not exist or the layout cannot store `hz`.
    pub fn set_report_rate_hz(&mut self, slot: RateSlot, hz: u32) -> bool {
        let Some(at) = self.rate_offset(slot) else {
            return false;
        };
        let value = match self.layout.rate_encoding {
            RateEncoding::IntervalMs => {
                if hz == 0 || 1000 % hz != 0 || !(1..=8).contains(&(1000 / hz)) {
                    return false;
                }
                (1000 / hz) as u8
            }
            RateEncoding::Code8061 => match (0..=6u8).find(|&code| 125u32 << code == hz) {
                Some(code) => code,
                None => return false,
            },
        };
        self.bytes[at] = value;
        true
    }

    /// Index (0 to 4) of the step the profile starts with.
    pub fn default_dpi(&self) -> usize {
        usize::from(self.bytes[self.layout.default_dpi]).min(DPI_STEPS - 1)
    }

    /// Ignored past the last step.
    pub fn set_default_dpi(&mut self, index: usize) {
        if index < DPI_STEPS {
            self.bytes[self.layout.default_dpi] = index as u8;
        }
    }

    /// Index (0 to 4) of the step used while a "DPI shift" button is held.
    pub fn shift_dpi(&self) -> usize {
        usize::from(self.bytes[self.layout.shift_dpi]).min(DPI_STEPS - 1)
    }

    /// Ignored past the last step.
    pub fn set_shift_dpi(&mut self, index: usize) {
        if index < DPI_STEPS {
            self.bytes[self.layout.shift_dpi] = index as u8;
        }
    }

    fn dpi_offset(&self, index: usize) -> usize {
        self.layout.dpi + index * self.layout.dpi_encoding.size()
    }

    /// DPI step `index` (0 to 4). Panics past the last step.
    pub fn dpi_step(&self, index: usize) -> DpiStep {
        assert!(index < DPI_STEPS, "DPI step {index} out of range");
        let at = self.dpi_offset(index);
        let b = &self.bytes;
        let x = u16::from_le_bytes([b[at], b[at + 1]]);
        match self.layout.dpi_encoding {
            DpiEncoding::Single => DpiStep { x, y: x, lod: 0 },
            DpiEncoding::XyLod => DpiStep {
                x,
                y: u16::from_le_bytes([b[at + 2], b[at + 3]]),
                lod: b[at + 4],
            },
        }
    }

    /// Sets step `index` to `dpi` on both axes, or switches it off with
    /// `None`. The lift-off distance is kept. Ignored past the last step.
    pub fn set_dpi_step(&mut self, index: usize, dpi: Option<u16>) {
        if index >= DPI_STEPS {
            return;
        }
        let at = self.dpi_offset(index);
        let value = dpi.unwrap_or(0).to_le_bytes();
        self.bytes[at..at + 2].copy_from_slice(&value);
        if self.layout.dpi_encoding == DpiEncoding::XyLod {
            self.bytes[at + 2..at + 4].copy_from_slice(&value);
        }
    }

    /// Binding of button `index` (0 to 15). Panics past the last button.
    pub fn button(&self, index: usize) -> Binding {
        assert!(index < MAX_BUTTONS, "button {index} out of range");
        let at = self.layout.buttons + index * BINDING_SIZE;
        let mut raw = [0u8; BINDING_SIZE];
        raw.copy_from_slice(&self.bytes[at..at + BINDING_SIZE]);
        Binding::from_bytes(raw)
    }

    /// Ignored past the last button.
    pub fn set_button(&mut self, index: usize, binding: Binding) {
        if index < MAX_BUTTONS {
            let at = self.layout.buttons + index * BINDING_SIZE;
            self.bytes[at..at + BINDING_SIZE].copy_from_slice(&binding.to_bytes());
        }
    }

    /// The profile's name; empty when it has none.
    pub fn name(&self) -> String {
        let raw = &self.bytes[OFFSET_NAME..OFFSET_NAME + NAME_BYTES];
        if raw.iter().all(|&b| b == 0xff) {
            return String::new();
        }
        let units: Vec<u16> = raw
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    }

    /// Sets the name, cut to [`NAME_UNITS`] UTF-16 units (never inside a
    /// character). An empty name marks the profile as unnamed.
    pub fn set_name(&mut self, name: &str) {
        let raw = &mut self.bytes[OFFSET_NAME..OFFSET_NAME + NAME_BYTES];
        if name.is_empty() {
            raw.fill(0xff);
            return;
        }
        raw.fill(0);
        let mut units = Vec::new();
        for c in name.chars() {
            let mut buffer = [0u16; 2];
            let encoded = c.encode_utf16(&mut buffer);
            if units.len() + encoded.len() > NAME_UNITS {
                break;
            }
            units.extend_from_slice(encoded);
        }
        for (i, unit) in units.iter().enumerate() {
            raw[i * 2..i * 2 + 2].copy_from_slice(&unit.to_le_bytes());
        }
    }

    /// The effect of light `slot` (0 or 1; see [`Light::slot`]).
    pub fn lighting(&self, slot: usize) -> Lighting {
        let at = light_offset(slot);
        let mut raw = [0u8; LIGHTING_SIZE];
        raw.copy_from_slice(&self.bytes[at..at + LIGHTING_SIZE]);
        Lighting::from_bytes(raw)
    }

    pub fn set_lighting(&mut self, slot: usize, lighting: Lighting) {
        let at = light_offset(slot);
        self.bytes[at..at + LIGHTING_SIZE].copy_from_slice(&lighting.to_bytes());
    }
}

/// Overwrites the profile name in a raw profile sector with 0xff, as an
/// unnamed profile has it. Every known layout keeps the name at the same
/// place; sectors too short to hold it are left alone.
pub fn blank_name(sector: &mut [u8]) {
    if let Some(name) = sector.get_mut(OFFSET_NAME..OFFSET_NAME + NAME_BYTES) {
        name.fill(0xff);
    }
}

fn light_offset(slot: usize) -> usize {
    assert!(slot < LIGHT_SLOTS, "a profile stores {LIGHT_SLOTS} lights");
    OFFSET_LIGHTING + slot * LIGHTING_SIZE
}

/// The light this app edits on a mouse: which feature drives it, which of
/// the profile's light slots holds its effect, and the effects it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Light {
    pub feature: LightingFeature,
    /// Below [`LIGHT_SLOTS`].
    pub slot: usize,
    pub effects: Effects,
}

impl Light {
    /// Whether a profile may be set to `lighting`. Unknown effects are only
    /// ever kept as read.
    pub fn offers(&self, lighting: Lighting) -> bool {
        self.effects.offers(lighting)
    }
}

/// The slot of the main RGB light (feature 0x8071) in profiles of `format`
/// on a mouse with `zones` lighting zones (`None` when it did not say),
/// where it is known: the first slot when the mouse has a single zone
/// (verified on the G305 X in format 7 and the G102 LIGHTSYNC in format
/// 4), and in formats 6–7. Other mice keep their lighting as read;
/// libratbag moves the G502 X Plus's light (format 5) to the second slot,
/// and that mouse has more lights than a profile has slots.
pub fn rgb_light_slot(format: u8, zones: Option<u8>) -> Option<usize> {
    (zones == Some(1) || matches!(format, 6 | 7)).then_some(0)
}

/// The effects of [`Lighting`] this app can set that a light shows. Turning
/// the light off is always offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects {
    static_colour: bool,
    breathing: bool,
    two_colour: bool,
}

impl Effects {
    /// From the effect ids a mouse lists for the light (feature 0x8071);
    /// ids this app does not know are ignored.
    pub fn from_ids(ids: impl IntoIterator<Item = u16>) -> Self {
        let mut effects = Self {
            static_colour: false,
            breathing: false,
            two_colour: false,
        };
        for id in ids {
            match u8::try_from(id) {
                Ok(EFFECT_STATIC) => effects.static_colour = true,
                Ok(EFFECT_BREATHING) => effects.breathing = true,
                Ok(EFFECT_TWO_COLOUR) => effects.two_colour = true,
                _ => {}
            }
        }
        effects
    }

    pub fn offers(self, lighting: Lighting) -> bool {
        match lighting {
            Lighting::Off => true,
            Lighting::Static { .. } => self.static_colour,
            Lighting::Breathing { .. } => self.breathing,
            Lighting::TwoColour { .. } => self.two_colour,
            Lighting::Other(_) => false,
        }
    }
}

/// A colour as red, green, blue (0 to 255).
pub type Rgb = [u8; 3];

/// Shortest effect cycle accepted, in milliseconds.
pub const MIN_PERIOD_MS: u16 = 1000;
/// Longest effect cycle accepted, in milliseconds.
pub const MAX_PERIOD_MS: u16 = 20000;

/// A light effect, as stored in a profile. The effect ids are those of
/// feature 0x8071 (RGB effects). The layouts of `Off`, `Static` and
/// `Breathing` are libratbag's; `TwoColour` is read from the G305 X
/// factory profile (id 0x18: two colours, cycle, brightness).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lighting {
    Off,
    Static {
        colour: Rgb,
    },
    /// Fades one colour in and out.
    Breathing {
        colour: Rgb,
        period_ms: u16,
        /// 1 to 100 percent.
        brightness: u8,
    },
    /// Moves between two colours (the G305 X factory effect).
    TwoColour {
        first: Rgb,
        second: Rgb,
        period_ms: u16,
        brightness: u8,
    },
    /// An effect this app does not know, kept as read.
    Other([u8; LIGHTING_SIZE]),
}

/// The lighting feature a mouse has, which decides the effects its
/// profiles can show. Both keep the effect in the same profile block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LightingFeature {
    /// Feature 0x8070, on older mice (G703): off, static and breathing.
    ColourLed,
    /// Feature 0x8071 (G305 X, G102 LIGHTSYNC), whose mice list the effects
    /// each light shows: the G305 X has the two-colour wave, the G102
    /// LIGHTSYNC does not.
    Rgb,
}

impl LightingFeature {
    /// The effects to offer when the mouse does not list its own: off,
    /// static and breathing, and with 0x8071 the two-colour wave.
    pub fn default_effects(self) -> Effects {
        Effects {
            static_colour: true,
            breathing: true,
            two_colour: self == Self::Rgb,
        }
    }
}

const EFFECT_OFF: u8 = 0x00;
const EFFECT_STATIC: u8 = 0x01;
const EFFECT_BREATHING: u8 = 0x0a;
const EFFECT_TWO_COLOUR: u8 = 0x18;

impl Lighting {
    pub fn from_bytes(raw: [u8; LIGHTING_SIZE]) -> Self {
        let rgb = |at: usize| [raw[at], raw[at + 1], raw[at + 2]];
        let period = |at: usize| u16::from_be_bytes([raw[at], raw[at + 1]]);
        match raw[0] {
            EFFECT_OFF => Self::Off,
            EFFECT_STATIC => Self::Static { colour: rgb(1) },
            EFFECT_BREATHING => Self::Breathing {
                colour: rgb(1),
                period_ms: period(4),
                brightness: raw[7],
            },
            EFFECT_TWO_COLOUR => Self::TwoColour {
                first: rgb(1),
                second: rgb(4),
                period_ms: period(7),
                brightness: raw[9],
            },
            _ => Self::Other(raw),
        }
    }

    /// The 11 bytes to store. Periods and brightness are clamped to their
    /// ranges.
    pub fn to_bytes(self) -> [u8; LIGHTING_SIZE] {
        let mut raw = [0u8; LIGHTING_SIZE];
        let period = |ms: u16| ms.clamp(MIN_PERIOD_MS, MAX_PERIOD_MS).to_be_bytes();
        let brightness = |b: u8| b.clamp(1, 100);
        match self {
            Self::Off => {}
            Self::Static { colour } => {
                raw[0] = EFFECT_STATIC;
                raw[1..4].copy_from_slice(&colour);
            }
            Self::Breathing {
                colour,
                period_ms,
                brightness: b,
            } => {
                raw[0] = EFFECT_BREATHING;
                raw[1..4].copy_from_slice(&colour);
                raw[4..6].copy_from_slice(&period(period_ms));
                // Byte 6 is the waveform; 0 is the default curve.
                raw[7] = brightness(b);
            }
            Self::TwoColour {
                first,
                second,
                period_ms,
                brightness: b,
            } => {
                raw[0] = EFFECT_TWO_COLOUR;
                raw[1..4].copy_from_slice(&first);
                raw[4..7].copy_from_slice(&second);
                raw[7..9].copy_from_slice(&period(period_ms));
                raw[9] = brightness(b);
            }
            Self::Other(bytes) => raw = bytes,
        }
        raw
    }
}

/// What a button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// Acts as mouse button `n` (1 = left, 2 = right, 3 = middle,
    /// 4 = back, 5 = forward, up to 16).
    Mouse(u8),
    /// Presses a key: HID keyboard usage `key` with `modifiers` held
    /// (a [`modifier`] bit mask). `key` 0 sends only the modifiers.
    Key { modifiers: u8, key: u8 },
    /// Sends a consumer-control usage (media keys, volume, ...).
    Consumer(u16),
    /// A function handled by the mouse itself (DPI, profiles, ...).
    Special(Special),
    /// Does nothing.
    Disabled,
    /// No binding stored; the mouse uses its built-in behaviour.
    Unassigned,
    /// Anything else (macros, unknown kinds), kept as read.
    Other([u8; 4]),
}

/// Bits of the modifier mask in [`Binding::Key`] (HID modifier byte).
pub mod modifier {
    pub const CTRL: u8 = 0x01;
    pub const SHIFT: u8 = 0x02;
    pub const ALT: u8 = 0x04;
    pub const SUPER: u8 = 0x08;
}

const BINDING_HID: u8 = 0x80;
const BINDING_SPECIAL: u8 = 0x90;
const BINDING_UNASSIGNED: u8 = 0xff;
const HID_NONE: u8 = 0x00;
const HID_MOUSE: u8 = 0x01;
const HID_KEYBOARD: u8 = 0x02;
const HID_CONSUMER: u8 = 0x03;
/// Highest mouse button number a binding can hold (a 16-bit mask).
pub const MAX_MOUSE_BUTTON: u8 = 16;

impl Binding {
    /// Reads the 4 stored bytes.
    pub fn from_bytes(raw: [u8; 4]) -> Self {
        let word = u16::from_be_bytes([raw[2], raw[3]]);
        match (raw[0], raw[1]) {
            (BINDING_HID, HID_MOUSE) if word.count_ones() == 1 => {
                Self::Mouse(word.trailing_zeros() as u8 + 1)
            }
            (BINDING_HID, HID_KEYBOARD) => Self::Key {
                modifiers: raw[2],
                key: raw[3],
            },
            (BINDING_HID, HID_CONSUMER) => Self::Consumer(word),
            (BINDING_HID, HID_NONE) => Self::Disabled,
            (BINDING_SPECIAL, code) => match Special::from_code(code) {
                Some(special) => Self::Special(special),
                None => Self::Other(raw),
            },
            (BINDING_UNASSIGNED, _) => Self::Unassigned,
            _ => Self::Other(raw),
        }
    }

    /// The 4 bytes to store.
    pub fn to_bytes(self) -> [u8; 4] {
        match self {
            Self::Mouse(n) => {
                let n = n.clamp(1, MAX_MOUSE_BUTTON);
                let [hi, lo] = (1u16 << (n - 1)).to_be_bytes();
                [BINDING_HID, HID_MOUSE, hi, lo]
            }
            Self::Key { modifiers, key } => [BINDING_HID, HID_KEYBOARD, modifiers, key],
            Self::Consumer(usage) => {
                let [hi, lo] = usage.to_be_bytes();
                [BINDING_HID, HID_CONSUMER, hi, lo]
            }
            Self::Special(special) => [BINDING_SPECIAL, special.code(), 0, 0],
            Self::Disabled => [BINDING_HID, HID_NONE, 0, 0],
            Self::Unassigned => [0xff; 4],
            Self::Other(raw) => raw,
        }
    }
}

/// Functions the mouse handles itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Special {
    WheelLeft,
    WheelRight,
    DpiUp,
    DpiDown,
    /// Next DPI step, back to the first after the last (the DPI button).
    DpiCycle,
    DpiDefault,
    /// The DPI-shift step while held ("sniper" button).
    DpiShift,
    ProfileNext,
    ProfilePrevious,
    ProfileCycle,
    /// Use the G-shift bindings while held.
    GShift,
    /// Show the battery level on the mouse's light.
    BatteryLevel,
}

impl Special {
    pub const ALL: [Special; 12] = [
        Self::DpiCycle,
        Self::DpiUp,
        Self::DpiDown,
        Self::DpiDefault,
        Self::DpiShift,
        Self::ProfileCycle,
        Self::ProfileNext,
        Self::ProfilePrevious,
        Self::WheelLeft,
        Self::WheelRight,
        Self::GShift,
        Self::BatteryLevel,
    ];

    fn code(self) -> u8 {
        match self {
            Self::WheelLeft => 0x01,
            Self::WheelRight => 0x02,
            Self::DpiUp => 0x03,
            Self::DpiDown => 0x04,
            Self::DpiCycle => 0x05,
            Self::DpiDefault => 0x06,
            Self::DpiShift => 0x07,
            Self::ProfileNext => 0x08,
            Self::ProfilePrevious => 0x09,
            Self::ProfileCycle => 0x0a,
            Self::GShift => 0x0b,
            Self::BatteryLevel => 0x0c,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.code() == code)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::WheelLeft => "Scroll left",
            Self::WheelRight => "Scroll right",
            Self::DpiUp => "DPI up",
            Self::DpiDown => "DPI down",
            Self::DpiCycle => "DPI cycle",
            Self::DpiDefault => "DPI default",
            Self::DpiShift => "DPI shift (hold)",
            Self::ProfileNext => "Next profile",
            Self::ProfilePrevious => "Previous profile",
            Self::ProfileCycle => "Cycle profiles",
            Self::GShift => "G-shift (hold)",
            Self::BatteryLevel => "Show battery level",
        }
    }
}

/// One entry of the profile directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub sector: u16,
    /// Whether profile switching visits this profile.
    pub enabled: bool,
}

/// Reads the entries of a directory sector. Stops at an entry starting
/// 0xffff or at the CRC.
pub fn parse_directory(sector: &[u8]) -> Vec<DirectoryEntry> {
    let usable = sector.len().saturating_sub(2);
    sector[..usable]
        .as_chunks::<DIRECTORY_ENTRY_SIZE>()
        .0
        .iter()
        .map(|e| (u16::from_be_bytes([e[0], e[1]]), e[2]))
        .take_while(|&(sector, _)| sector != 0xffff)
        .map(|(sector, enabled)| DirectoryEntry {
            sector,
            enabled: enabled != 0,
        })
        .collect()
}

/// A directory sector of `size` bytes listing `entries`, with its CRC.
/// Entries that do not fit are left out.
pub fn build_directory(entries: &[DirectoryEntry], size: usize) -> Vec<u8> {
    let mut sector = vec![0xff; size];
    let room = size.saturating_sub(2 + DIRECTORY_ENTRY_SIZE) / DIRECTORY_ENTRY_SIZE;
    for (i, entry) in entries.iter().take(room).enumerate() {
        let at = i * DIRECTORY_ENTRY_SIZE;
        sector[at..at + 2].copy_from_slice(&entry.sector.to_be_bytes());
        sector[at + 2] = u8::from(entry.enabled);
        sector[at + 3] = 0;
    }
    seal_sector(&mut sector);
    sector
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The G305 X Superlight's factory profile (sector 0x0101), as read
    /// from the device.
    pub const G305X_FACTORY: &str = concat!(
        "0303000020032003 00b004b004004006 4006006009600900 800c800c00000000",
        "00ff00ffffffffff ffffffff3c002c01 8001000180010002 8001000480010008",
        "8001001090050000 ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff 183fe1fffeabfd1b 5864000000000000",
        "00000000000019fe abfd0000000fa064 0000000000000000 0000000000ffff",
    );

    pub fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    fn factory() -> Profile {
        Profile::from_sector(7, &hex(G305X_FACTORY)).unwrap()
    }

    #[test]
    fn the_factory_profile_reads_as_the_mouse_behaves() {
        let p = factory();
        assert_eq!(p.report_rate_hz(RateSlot::Wireless), Some(1000));
        assert_eq!(p.report_rate_hz(RateSlot::Single), None);
        assert_eq!(p.default_dpi(), 0);
        let dpis: Vec<u16> = (0..DPI_STEPS).map(|i| p.dpi_step(i).x).collect();
        assert_eq!(dpis, [800, 1200, 1600, 2400, 3200]);
        assert_eq!(p.button(0), Binding::Mouse(1));
        assert_eq!(p.button(4), Binding::Mouse(5));
        assert_eq!(p.button(5), Binding::Special(Special::DpiCycle));
        assert_eq!(p.button(6), Binding::Unassigned);
        assert_eq!(p.name(), "");
    }

    #[test]
    fn editing_changes_only_the_edited_bytes() {
        let original = hex(G305X_FACTORY);
        let mut p = factory();
        p.set_dpi_step(1, Some(1000));
        let sector = p.to_sector();
        let changed: Vec<usize> = (0..PROFILE_SIZE - 2)
            .filter(|&i| sector[i] != original[i])
            .collect();
        // X and Y of step 1, little-endian 1000 = e8 03 (was b0 04).
        assert_eq!(changed, [9, 10, 11, 12]);
        assert!(sector_crc_ok(&sector));
    }

    #[test]
    fn a_switched_off_step_is_zero() {
        let mut p = factory();
        p.set_dpi_step(4, None);
        assert!(!p.dpi_step(4).is_on());
        assert_eq!(p.dpi_step(4).lod, 0);
        assert!(p.dpi_step(3).is_on());
    }

    #[test]
    fn every_binding_kind_survives_a_round_trip() {
        let bindings = [
            Binding::Mouse(1),
            Binding::Mouse(16),
            Binding::Key {
                modifiers: modifier::CTRL | modifier::SHIFT,
                key: 0x06,
            },
            Binding::Consumer(0x00cd),
            Binding::Special(Special::DpiShift),
            Binding::Disabled,
            Binding::Unassigned,
            Binding::Other([0x00, 0x01, 0x00, 0x20]),
        ];
        for binding in bindings {
            assert_eq!(Binding::from_bytes(binding.to_bytes()), binding);
        }
        for special in Special::ALL {
            let b = Binding::Special(special);
            assert_eq!(Binding::from_bytes(b.to_bytes()), b);
        }
    }

    #[test]
    fn a_mouse_mask_with_two_buttons_is_kept_as_read() {
        let raw = [0x80, 0x01, 0x00, 0x03];
        assert_eq!(Binding::from_bytes(raw), Binding::Other(raw));
    }

    #[test]
    fn names_round_trip_and_are_cut_at_24_units() {
        let mut p = factory();
        p.set_name("Gaming 🎮");
        assert_eq!(p.name(), "Gaming 🎮");
        p.set_name(&"x".repeat(30));
        assert_eq!(p.name(), "x".repeat(24));
        // The emoji takes two units and would not fit after 23 letters.
        p.set_name(&format!("{}🎮", "y".repeat(23)));
        assert_eq!(p.name(), "y".repeat(23));
        p.set_name("");
        assert_eq!(p.name(), "");
    }

    #[test]
    fn indices_past_the_end_are_ignored() {
        let mut p = factory();
        let before = p.clone();
        p.set_default_dpi(5);
        p.set_shift_dpi(9);
        p.set_dpi_step(5, Some(400));
        p.set_button(16, Binding::Disabled);
        assert_eq!(p, before);
    }

    #[test]
    fn unsupported_formats_and_sizes_are_refused() {
        let sector = hex(G305X_FACTORY);
        assert_eq!(
            Profile::from_sector(8, &sector),
            Err(ProfileError::UnsupportedFormat(8))
        );
        assert!(matches!(
            Profile::from_sector(7, &sector[..200]),
            Err(ProfileError::WrongSize { .. })
        ));
    }

    #[test]
    fn the_crc_is_ccitt_false() {
        // Standard check value of CRC-16/CCITT-FALSE.
        assert_eq!(crc_ccitt(b"123456789"), 0x29b1);
        let mut sector = vec![1u8; 10];
        assert!(!sector_crc_ok(&sector));
        seal_sector(&mut sector);
        assert!(sector_crc_ok(&sector));
        assert!(!sector_crc_ok(&[0]));
    }

    #[test]
    fn the_directory_round_trips() {
        let entries = [
            DirectoryEntry {
                sector: 1,
                enabled: true,
            },
            DirectoryEntry {
                sector: 2,
                enabled: false,
            },
        ];
        let sector = build_directory(&entries, PROFILE_SIZE);
        assert_eq!(&sector[..10], &[0, 1, 1, 0, 0, 2, 0, 0, 0xff, 0xff]);
        assert!(sector_crc_ok(&sector));
        assert_eq!(parse_directory(&sector), entries);
    }

    #[test]
    fn the_factory_directory_lists_one_profile() {
        let rom = hex("010101ffffff0304 0506000102030506");
        assert_eq!(
            parse_directory(&rom),
            [DirectoryEntry {
                sector: 0x0101,
                enabled: true
            }]
        );
        assert_eq!(parse_directory(&[0xff; 255]), []);
    }

    #[test]
    fn the_factory_light_is_a_cyan_to_pink_wave() {
        assert_eq!(
            factory().lighting(0),
            Lighting::TwoColour {
                first: [0x3f, 0xe1, 0xff],
                second: [0xfe, 0xab, 0xfd],
                period_ms: 7000,
                brightness: 100,
            }
        );
        // Written back unchanged, byte for byte.
        let mut p = factory();
        p.set_lighting(0, p.lighting(0));
        assert_eq!(
            p.to_sector()[..PROFILE_SIZE - 2],
            hex(G305X_FACTORY)[..PROFILE_SIZE - 2]
        );
    }

    #[test]
    fn light_effects_round_trip_and_clamp() {
        let effects = [
            Lighting::Off,
            Lighting::Static {
                colour: [255, 0, 10],
            },
            Lighting::Breathing {
                colour: [1, 2, 3],
                period_ms: 4000,
                brightness: 50,
            },
            Lighting::Other([0x15, 0, 0, 0, 0, 0, 0, 0x0f, 0xa0, 0x64, 0]),
        ];
        for effect in effects {
            assert_eq!(Lighting::from_bytes(effect.to_bytes()), effect);
        }
        let wild = Lighting::Breathing {
            colour: [0; 3],
            period_ms: 50,
            brightness: 0,
        };
        assert_eq!(
            Lighting::from_bytes(wild.to_bytes()),
            Lighting::Breathing {
                colour: [0; 3],
                period_ms: MIN_PERIOD_MS,
                brightness: 1,
            }
        );
    }

    #[test]
    fn without_a_list_the_two_colour_wave_needs_rgb_lighting() {
        let wave = Lighting::TwoColour {
            first: [0; 3],
            second: [255; 3],
            period_ms: 5000,
            brightness: 100,
        };
        let red = Lighting::Static {
            colour: [255, 0, 0],
        };
        let rgb = LightingFeature::Rgb.default_effects();
        let led = LightingFeature::ColourLed.default_effects();
        assert!(rgb.offers(wave));
        assert!(!led.offers(wave));
        assert!(led.offers(red));
        assert!(!rgb.offers(Lighting::Other([0x15; 11])));
    }

    #[test]
    fn every_layout_keeps_clear_of_the_shared_fields() {
        let mut formats = Vec::new();
        for layout in &LAYOUTS {
            let dpi_end = layout.dpi + DPI_STEPS * layout.dpi_encoding.size();
            let buttons_end = layout.buttons + MAX_BUTTONS * BINDING_SIZE;
            assert!(dpi_end <= layout.buttons && buttons_end <= OFFSET_NAME);
            let header = [layout.default_dpi, layout.shift_dpi]
                .into_iter()
                .chain(layout.rates.iter().map(|&(_, at)| at));
            for at in header {
                assert!(at < layout.dpi, "{layout:?}");
            }
            formats.extend_from_slice(layout.formats);
        }
        let count = formats.len();
        formats.sort_unstable();
        formats.dedup();
        assert_eq!(formats.len(), count, "a format is listed twice");
    }

    #[test]
    fn report_rate_masks_become_hz() {
        assert_eq!(rates_from_8061_mask(0x0f), [125, 250, 500, 1000]);
        assert_eq!(rates_from_8061_mask(0x7f).last(), Some(&8000));
        // The G305: 1, 2, 4 and 8 ms.
        assert_eq!(rates_from_8060_mask(0x8b), [1000, 500, 250, 125]);
        // 3 ms is 333.3 Hz and is left out.
        assert_eq!(rates_from_8060_mask(0x04), []);
    }

    /// The G305's factory profile (format 3, sector 0x0101).
    /// The G102 LIGHTSYNC's user profile (format 4) as G HUB left it, with
    /// its name blanked: DPI 700, 1000 and 8000, buttons left, right, X,
    /// middle, Escape, DPI cycle, orange breathing light. The blanking left
    /// its CRC stale.
    const G102_USER: &str = concat!(
        "010000bc02e80340 1f401f401fffffff ffffffffffffffff ffffffffffffffff",
        "8001000180010002 8002001b80010004 800200299005ff24 ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff 0a9f71001388002c 0000000116230000",
        "0000000000000a9f 71001388002c0000 0001162300000000 00000000ff50ee",
    );

    #[test]
    fn a_g102_lightsync_profile_reads_in_format_4() {
        let bytes = hex(G102_USER);
        assert_eq!(bytes.len(), PROFILE_SIZE);
        let p = Profile::from_sector(4, &bytes).unwrap();
        assert_eq!(p.report_rate_hz(RateSlot::Single), Some(1000));
        let dpis: Vec<u16> = (0..DPI_STEPS).map(|i| p.dpi_step(i).x).collect();
        assert_eq!(dpis, [700, 1000, 8000, 8000, 8000]);
        assert_eq!(p.default_dpi(), 0);
        assert_eq!(
            p.button(2),
            Binding::Key {
                modifiers: 0,
                key: 0x1b
            }
        );
        assert_eq!(
            p.button(4),
            Binding::Key {
                modifiers: 0,
                key: 0x29
            }
        );
        assert_eq!(p.button(5), Binding::Special(Special::DpiCycle));
        assert_eq!(
            p.lighting(0),
            Lighting::Breathing {
                colour: [0x9f, 0x71, 0x00],
                period_ms: 5000,
                brightness: 44,
            }
        );
        // The name was blanked after reading, so only the CRC differs.
        let body = PROFILE_SIZE - 2;
        assert_eq!(p.to_sector()[..body], bytes[..body]);
    }

    #[test]
    fn a_light_offers_only_the_effects_its_mouse_lists() {
        // The G102 LIGHTSYNC's list: off, static, cycle, wave, breathing,
        // and two more.
        let g102 = Effects::from_ids([0x00, 0x01, 0x03, 0x04, 0x0a, 0x0d, 0x0e]);
        let two = Lighting::TwoColour {
            first: [1, 2, 3],
            second: [4, 5, 6],
            period_ms: 2000,
            brightness: 50,
        };
        assert!(g102.offers(Lighting::Off));
        assert!(g102.offers(Lighting::Static { colour: [1, 2, 3] }));
        assert!(!g102.offers(two));
        assert!(LightingFeature::Rgb.default_effects().offers(two));
        assert!(!LightingFeature::ColourLed.default_effects().offers(two));
        assert_eq!(rgb_light_slot(4, Some(1)), Some(0));
        assert_eq!(rgb_light_slot(5, Some(3)), None);
        assert_eq!(rgb_light_slot(5, None), None);
        assert_eq!(rgb_light_slot(7, None), Some(0));
    }

    const G305_FACTORY: &str = concat!(
        "0101009001200340 06800c0000ffffff ff00ffffffffffff ffffffffffffffff",
        "8001000180010002 8001000480010008 8001001090050000 ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff 0000000000001f40 0000000000000000",
        "001f40000000ffff ffffffffffffffff ffffffffffffffff ffffffffffffff",
    );

    /// The user profile found on the same G305, written by other software.
    const G305_USER: &str = concat!(
        "0101009001200340 06800c0000ffffff ffffffffffffffff ffffffffffffffff",
        "8001000180010002 8002001b80010004 800100109005ff00 ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
        "0000000000000000 0000000000000000 0000000000000000 0000000000000000",
        "0000000000000000 0000000000000000 0000000000000000 0000000000000000",
        "0000000000000000 0000000000000000 0000000000000000 00000000ff31c2",
    );

    #[test]
    fn the_g305_factory_profile_reads_in_the_classic_layout() {
        let p = Profile::from_sector(3, &hex(G305_FACTORY)).unwrap();
        let dpis: Vec<u16> = (0..DPI_STEPS).map(|i| p.dpi_step(i).x).collect();
        assert_eq!(dpis, [400, 800, 1600, 3200, 0]);
        assert!(!p.dpi_step(4).is_on());
        assert_eq!(p.default_dpi(), 1);
        assert_eq!(p.rate_slots().collect::<Vec<_>>(), [RateSlot::Single]);
        assert_eq!(p.report_rate_hz(RateSlot::Single), Some(1000));
        assert_eq!(p.button(3), Binding::Mouse(4));
        assert_eq!(p.button(5), Binding::Special(Special::DpiCycle));
    }

    #[test]
    fn the_g305_user_profile_has_a_valid_crc_and_a_key_binding() {
        let sector = hex(G305_USER);
        assert!(sector_crc_ok(&sector));
        let p = Profile::from_sector(3, &sector).unwrap();
        assert_eq!(
            p.button(2),
            Binding::Key {
                modifiers: 0,
                key: 0x1b
            }
        );
        assert_eq!(p.name(), "");
        // Rewriting it unchanged gives the same sector, CRC included.
        assert_eq!(p.to_sector(), sector);
    }

    #[test]
    fn classic_edits_touch_only_their_bytes() {
        let original = hex(G305_FACTORY);
        let mut p = Profile::from_sector(3, &original).unwrap();
        p.set_dpi_step(4, Some(6400));
        p.set_default_dpi(4);
        assert!(p.set_report_rate_hz(RateSlot::Single, 500));
        assert!(!p.set_report_rate_hz(RateSlot::Single, 2000));
        assert!(!p.set_report_rate_hz(RateSlot::Wired, 500));
        p.set_button(0, Binding::Mouse(2));
        let sector = p.to_sector();
        let changed: Vec<usize> = (0..PROFILE_SIZE - 2)
            .filter(|&i| sector[i] != original[i])
            .collect();
        // Rate (0), default step (1), step 5 (11 and 12; 6400 is 00 19, so
        // only 12 differs from 0), button 1 (35).
        assert_eq!(changed, [0, 1, 12, 35]);
        assert_eq!(p.dpi_step(4).x, 6400);
        assert_eq!(p.report_rate_hz(RateSlot::Single), Some(500));
    }

    #[test]
    fn extended_report_rates_are_stored_as_codes() {
        let mut p = factory();
        assert!(p.set_report_rate_hz(RateSlot::Wireless, 8000));
        assert!(!p.set_report_rate_hz(RateSlot::Wired, 300));
        assert!(!p.set_report_rate_hz(RateSlot::Single, 1000));
        assert_eq!(p.report_rate_hz(RateSlot::Wireless), Some(8000));
        assert_eq!(p.report_rate_hz(RateSlot::Wired), Some(1000));
        assert_eq!(p.to_sector()[0], 6);
    }
}
