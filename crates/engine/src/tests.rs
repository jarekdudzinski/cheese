//! Engine tests against simulated mice: a G305 X and a G305 behind a
//! receiver, and a G703 on a cable.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cheese_core::profile::{
    Binding, DIRECTORY_SECTOR, Light, Lighting, LightingFeature, Special, parse_directory,
    sector_crc_ok,
};

use super::*;

const TIMEOUT: Duration = Duration::from_secs(10);
const SECTOR: usize = 255;
const FACTORY_SECTOR: u16 = 0x0101;

/// The G305 X Superlight's factory profile, as read from the device.
const FACTORY: &str = concat!(
    "0303000020032003 00b004b004004006 4006006009600900 800c800c00000000",
    "00ff00ffffffffff ffffffff3c002c01 8001000180010002 8001000480010008",
    "8001001090050000 ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff 183fe1fffeabfd1b 5864000000000000",
    "00000000000019fe abfd0000000fa064 0000000000000000 0000000000ffff",
);
/// The G305's factory profile (format 3).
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
/// The G102 LIGHTSYNC's factory profile (format 4).
const G102_FACTORY: &str = concat!(
    "0101009001200340 06800c0000ffffff ff00ffffffffffff ffffffffffffffff",
    "8001000180010002 8001000480010008 800100109005ffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff",
    "ffffffffffffffff ffffffffffffffff 0400000000000040 01001f0400000000",
    "00004001001f00ff ffffffffffffffff ffffffffffffffff ffffffffffffff",
);
/// Its DPI list, three pages joined.
const DPI_LIST: &str =
    "0064e00100c8e00201f4e00503e8e00a07d0e0141388e0322710e0644e20e07d7d00e0c8abe00000";

/// The simulated G305 X's unit id, which a report must never hold.
const UNIT_ID: [u8; 4] = [0xde, 0xad, 0xbe, 0xef];

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

/// What the simulated mouse holds; shared so tests can look inside.
struct FakeMouse {
    /// Device index it answers at: 1 behind a receiver, 0xff on a cable.
    device: u8,
    name: &'static [u8],
    features: Vec<u16>,
    /// The location of each 0x8070 lighting zone.
    led_zones: Vec<u16>,
    /// The effect ids of each 0x8071 lighting zone; none when the mouse
    /// does not describe its zones.
    rgb_zones: Vec<Vec<u16>>,
    /// Profile slots and the description reply's other fields.
    profile_count: u8,
    format: u8,
    memory: HashMap<u16, Vec<u8>>,
    current: u16,
    mode: u8,
    /// (sector, bytes promised, bytes received) of a write in progress.
    writing: Option<(u16, usize, Vec<u8>)>,
    /// Sectors written, in order.
    written: Vec<u16>,
    /// Button reporting (0x8110) is on.
    spying: bool,
    /// Button-spy events still to send: the two mask bytes.
    spy_events: VecDeque<[u8; 2]>,
    /// How many of the next reports are rejected with a broken pipe.
    rejects: usize,
}

impl FakeMouse {
    /// A G305: format 3, one user profile, the older features.
    fn g305() -> Self {
        let mut mouse = Self::new();
        // Solaar lists 0x8070 for it, though its only light is the DPI
        // indicator; its zone location here is a guess.
        mouse.features = vec![
            0x0000, 0x0001, 0x0005, 0x1000, 0x2201, 0x8060, 0x8100, 0x8070,
        ];
        mouse.led_zones = vec![0x0000];
        mouse.format = 3;
        mouse.profile_count = 1;
        mouse.memory.insert(FACTORY_SECTOR, hex(G305_FACTORY));
        mouse
    }

    /// A G703 on its cable, with the features Solaar lists for it: battery
    /// voltage (0x1001) and colour LED effects (0x8070). Its real profile
    /// format and factory sector are not known here; format 3 and the G305's
    /// factory sector stand in.
    fn g703() -> Self {
        let mut mouse = Self::g305();
        mouse.device = 0xff;
        mouse.name = b"G703 LIGHTSPEED Wireless Gaming Mouse";
        mouse.features = vec![
            0x0000, 0x0001, 0x0005, 0x1001, 0x2201, 0x8060, 0x8100, 0x8110, 0x8070,
        ];
        mouse.led_zones = vec![0x0002];
        mouse
    }

    /// A G502 X Plus behind a receiver, with the features Solaar lists for
    /// it, in profile format 5 (as libratbag users report). Its factory
    /// sector is not known here; the G305's stands in.
    fn g502_x_plus() -> Self {
        let mut mouse = Self::g305();
        mouse.name = b"G502 X PLUS";
        mouse.features = vec![
            0x0000, 0x0001, 0x0005, 0x1004, 0x2201, 0x8060, 0x8100, 0x8110, 0x8071,
        ];
        mouse.led_zones = Vec::new();
        mouse.rgb_zones = vec![vec![0x00, 0x01, 0x0a]; 3];
        mouse.format = 5;
        mouse
    }

    /// A G102 LIGHTSYNC on its cable, as it answered: format 4, one user
    /// profile, the older DPI and rate features, and one RGB zone whose
    /// effects do not include the two-colour wave.
    fn g102() -> Self {
        let mut mouse = Self::g305();
        mouse.device = 0xff;
        mouse.name = b"G102 LIGHTSYNC Gaming Mouse";
        mouse.features = vec![
            0x0000, 0x0001, 0x0003, 0x0005, 0x2201, 0x8060, 0x8071, 0x8100, 0x8110,
        ];
        mouse.led_zones = Vec::new();
        mouse.rgb_zones = vec![vec![0x00, 0x01, 0x03, 0x04, 0x0a, 0x0d, 0x0e]];
        mouse.format = 4;
        mouse.memory.insert(FACTORY_SECTOR, hex(G102_FACTORY));
        mouse
    }

    fn new() -> Self {
        let mut rom_directory = vec![0xff; SECTOR];
        rom_directory[..4].copy_from_slice(&[0x01, 0x01, 0x01, 0xff]);
        let memory = HashMap::from([(0x0100, rom_directory), (FACTORY_SECTOR, hex(FACTORY))]);
        Self {
            device: 1,
            name: b"G305 X SUPERLIGHT",
            led_zones: Vec::new(),
            rgb_zones: Vec::new(),
            features: vec![
                0x0000, 0x0001, 0x0005, 0x1004, 0x2202, 0x8061, 0x8100, 0x8110, 0x8071, 0x0003,
            ],
            format: 7,
            profile_count: 5,
            memory,
            current: FACTORY_SECTOR,
            mode: 1,
            writing: None,
            written: Vec::new(),
            spying: false,
            spy_events: VecDeque::new(),
            rejects: 0,
        }
    }

    fn sector(&self, sector: u16) -> Vec<u8> {
        self.memory
            .get(&sector)
            .cloned()
            .unwrap_or_else(|| vec![0xff; SECTOR])
    }

    /// The answer to one request, as the receiver would send it.
    fn answer(&mut self, request: &[u8]) -> Vec<u8> {
        let (device, index, function_byte) = (request[1], request[2], request[3]);
        let params = &request[4..];
        let error_v1 = |code| vec![0x10, device, 0x8f, index, function_byte, code, 0];
        let error_v2 = |code| {
            let mut r = vec![0x11, device, 0xff, index, function_byte, code];
            r.resize(20, 0);
            r
        };
        if device != self.device {
            // The receiver itself (0xff) answers HID++ 1.0; empty slots
            // report an unknown device.
            return error_v1(if device == 0xff { 0x01 } else { 0x09 });
        }
        let Some(&feature) = self.features.get(usize::from(index)) else {
            return error_v2(0x06);
        };
        let function = function_byte >> 4;
        let be16 = |at: usize| u16::from_be_bytes([params[at], params[at + 1]]);
        let data: Result<Vec<u8>, u8> = match (feature, function) {
            (0x0000, 0) => {
                let id = be16(0);
                Ok(vec![
                    self.features.iter().position(|&f| f == id).unwrap_or(0) as u8,
                ])
            }
            (0x0000, 1) => Ok(vec![4, 2, params[2]]),
            (0x0001, 0) => Ok(vec![(self.features.len() - 1) as u8]),
            (0x0001, 1) => match self.features.get(usize::from(params[0])) {
                Some(id) => Ok(vec![(id >> 8) as u8, *id as u8, 0, 1]),
                None => Err(0x02),
            },
            // One entity; then the unit id, Lightspeed, model id 40bb.
            (0x0003, 0) => Ok([vec![1], UNIT_ID.to_vec(), vec![0, 0x04, 0x40, 0xbb]].concat()),
            // Then the product id and 4 bytes that might identify the unit.
            (0x0003, 1) => Ok([
                vec![
                    0, b'R', b'Q', b'M', 0x70, 0x01, 0x00, 0x12, 0x01, 0x40, 0xbb,
                ],
                UNIT_ID.to_vec(),
            ]
            .concat()),
            (0x0005, 0) => Ok(vec![self.name.len() as u8]),
            (0x0005, 1) => Ok(self.name[usize::from(params[0]).min(self.name.len())..].to_vec()),
            (0x1004, 1) => Ok(vec![61, 4]),
            (0x2202, 2) => {
                let list = hex(DPI_LIST);
                let page = usize::from(params[2]);
                let mut out = vec![params[0], params[1], params[2]];
                out.extend(list.iter().skip(page * 13).take(13));
                Ok(out)
            }
            (0x8061, 0) => Ok(vec![0, if params[0] == 1 { 0x7f } else { 0x0f }]),
            (0x8100, 0) => Ok(vec![
                1,
                self.format,
                1,
                self.profile_count,
                1,
                6,
                16,
                0x00,
                0xff,
                0x0a,
                4,
            ]),
            // The G305's older features.
            (0x1000, 0) => Ok(vec![90, 50, 0]),
            (0x8071, 0) if !self.rgb_zones.is_empty() => {
                let zones = &self.rgb_zones;
                match (params[0], params[1]) {
                    (0xff, _) => Ok(vec![0xff, 0, zones.len() as u8, 0, 3, 0, 4]),
                    (zone, 0xff) => match zones.get(usize::from(zone)) {
                        Some(effects) => Ok(vec![zone, 0, 0, 2, effects.len() as u8, 1]),
                        None => Err(0x02),
                    },
                    (zone, n) => match zones
                        .get(usize::from(zone))
                        .and_then(|e| e.get(usize::from(n)))
                    {
                        Some(id) => Ok(vec![zone, n, (id >> 8) as u8, *id as u8]),
                        None => Err(0x02),
                    },
                }
            }
            (0x8070, 0) => Ok(vec![self.led_zones.len() as u8, 0, 0, 0, 0]),
            (0x8070, 1) => match self.led_zones.get(usize::from(params[0])) {
                Some(location) => {
                    let [high, low] = location.to_be_bytes();
                    Ok(vec![params[0], high, low, 3, 0])
                }
                None => Err(0x02),
            },
            // The G703's: 3795 mV, discharging.
            (0x1001, 0) => Ok(vec![0x0e, 0xd3, 0]),
            (0x2201, 1) => Ok(vec![0, 0x00, 0xc8, 0xe0, 0x32, 0x2e, 0xe0, 0, 0]),
            (0x8060, 0) => Ok(vec![0x8b]),
            (0x8100, 1) => {
                self.mode = params[0];
                Ok(vec![])
            }
            (0x8100, 2) => Ok(vec![self.mode]),
            (0x8100, 3) => {
                let sector = be16(0);
                let listed = parse_directory(&self.sector(DIRECTORY_SECTOR))
                    .iter()
                    .any(|e| e.sector == sector);
                let valid =
                    sector == FACTORY_SECTOR || (listed && sector_crc_ok(&self.sector(sector)));
                if valid {
                    self.current = sector;
                    Ok(vec![])
                } else {
                    Err(0x02)
                }
            }
            (0x8110, 1) => {
                self.spying = true;
                Ok(vec![])
            }
            (0x8110, 2) => {
                self.spying = false;
                Ok(vec![])
            }
            (0x8100, 4) => Ok(self.current.to_be_bytes().to_vec()),
            (0x8100, 5) => {
                let (sector, at) = (be16(0), usize::from(be16(2)));
                if at + 16 > SECTOR {
                    Err(0x02)
                } else {
                    Ok(self.sector(sector)[at..at + 16].to_vec())
                }
            }
            (0x8100, 6) => {
                self.writing = Some((be16(0), usize::from(be16(4)), Vec::new()));
                Ok(vec![])
            }
            (0x8100, 7) => match &mut self.writing {
                Some((_, _, buffer)) => {
                    buffer.extend_from_slice(&params[..16]);
                    Ok(vec![])
                }
                None => Err(0x05),
            },
            (0x8100, 8) => match self.writing.take() {
                Some((sector, count, mut buffer)) if buffer.len() >= count => {
                    buffer.truncate(count);
                    self.memory.insert(sector, buffer);
                    self.written.push(sector);
                    Ok(vec![])
                }
                _ => Err(0x05),
            },
            _ => Err(0x07),
        };
        match data {
            Ok(mut data) => {
                let mut reply = vec![0x11, device, index, function_byte];
                data.resize(16, 0);
                reply.extend(data);
                reply
            }
            Err(code) => error_v2(code),
        }
    }
}

struct FakeTransport {
    mouse: Arc<Mutex<FakeMouse>>,
    pending: VecDeque<Vec<u8>>,
}

impl Transport for FakeTransport {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        let mut mouse = self.mouse.lock().unwrap();
        if mouse.rejects > 0 {
            mouse.rejects -= 1;
            // EPIPE, as hidraw returns it.
            return Err(io::Error::from_raw_os_error(32));
        }
        // A notification first, as a real device sends them at any time.
        self.pending
            .push_back(vec![0x11, mouse.device, 0x08, 0x00, 61, 0, 0]);
        let answer = mouse.answer(report);
        drop(mouse);
        self.pending.push_back(answer);
        Ok(())
    }

    fn read(&mut self, _timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        if let Some(report) = self.pending.pop_front() {
            return Ok(Some(report));
        }
        let mut mouse = self.mouse.lock().unwrap();
        let index = mouse.features.iter().position(|&f| f == 0x8110);
        if mouse.spying
            && let (Some(index), Some(mask)) = (index, mouse.spy_events.pop_front())
        {
            let mut event = vec![0x11, mouse.device, index as u8, 0x00, mask[0], mask[1]];
            event.resize(20, 0);
            return Ok(Some(event));
        }
        // Nothing to say; a real device would make the caller wait.
        drop(mouse);
        thread::sleep(Duration::from_millis(1));
        Ok(None)
    }
}

fn engine_with(mouse: FakeMouse) -> (Engine, Arc<Mutex<FakeMouse>>) {
    let mouse = Arc::new(Mutex::new(mouse));
    let shared = mouse.clone();
    let discover: Discover = Box::new(move || Discovery {
        nodes: vec![Node {
            label: "fake".to_owned(),
            transport: Box::new(FakeTransport {
                mouse: shared.clone(),
                pending: VecDeque::new(),
            }),
        }],
        problems: Vec::new(),
    });
    let mut engine = Engine::new(discover, Arc::new(|| {}));
    wait_until(&mut engine, |e| e.busy().is_none());
    (engine, mouse)
}

fn loaded() -> (Engine, Arc<Mutex<FakeMouse>>) {
    let (engine, mouse) = engine_with(FakeMouse::new());
    assert!(engine.mouse().is_some(), "error: {:?}", engine.error());
    (engine, mouse)
}

fn wait_until(engine: &mut Engine, done: impl Fn(&Engine) -> bool) {
    let start = Instant::now();
    loop {
        engine.tick();
        if done(engine) {
            return;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "timed out waiting for the engine"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn run(engine: &mut Engine, command: Command) {
    engine.execute(command);
    wait_until(engine, |e| e.busy().is_none());
}

fn dpis(engine: &Engine, slot: usize) -> Vec<u16> {
    let p = engine.draft(slot).unwrap();
    (0..DPI_STEPS).map(|i| p.dpi_step(i).x).collect()
}

#[test]
fn the_mouse_is_found_and_read_with_its_factory_profile() {
    let (engine, _) = loaded();
    let state = engine.mouse().unwrap();
    assert_eq!(state.name, "G305 X SUPERLIGHT");
    assert_eq!(state.battery, Some(61));
    assert_eq!(state.memory.button_count, 6);
    assert_eq!(state.slots.len(), 5);
    assert!(state.slots.iter().all(|s| s.profile.is_none()));
    assert_eq!(state.factory[0].0, FACTORY_SECTOR);
    assert_eq!(state.dpi_ranges.as_ref().unwrap().max(), 44000);
    assert_eq!(
        state.report_rates[0],
        (
            RateSlot::Wireless,
            vec![125, 250, 500, 1000, 2000, 4000, 8000]
        )
    );
    assert_eq!(engine.mice().len(), 1);
    assert!(!engine.is_dirty());
}

#[test]
fn a_new_profile_is_saved_and_put_to_use() {
    let (mut engine, mouse) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SetDpi {
        step: 0,
        dpi: Some(900),
    });
    assert!(engine.is_dirty());
    run(&mut engine, Command::Save);

    assert_eq!(engine.error(), None);
    let fake = mouse.lock().unwrap();
    assert_eq!(fake.written, [1, DIRECTORY_SECTOR]);
    assert!(sector_crc_ok(&fake.sector(1)));
    assert_eq!(fake.current, 1);
    drop(fake);
    // The reload shows what the mouse now holds.
    assert!(!engine.is_dirty());
    assert_eq!(engine.mouse().unwrap().active_sector, 1);
    assert_eq!(dpis(&engine, 0), [900, 1200, 1600, 2400, 3200]);
}

#[test]
fn dpi_steps_can_be_switched_off_but_one_always_stays() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    for step in [0, 2, 3, 4] {
        engine.execute(Command::SetDpi { step, dpi: None });
    }
    assert_eq!(dpis(&engine, 0), [0, 1200, 0, 0, 0]);
    // The default and shift steps moved off the switched-off first step.
    assert_eq!(engine.draft(0).unwrap().default_dpi(), 1);
    assert_eq!(engine.draft(0).unwrap().shift_dpi(), 1);
    engine.execute(Command::SetDpi { step: 1, dpi: None });
    assert_eq!(dpis(&engine, 0), [0, 1200, 0, 0, 0]);
    // A switched-off step cannot become the default.
    engine.execute(Command::SetDefaultDpi(3));
    assert_eq!(engine.draft(0).unwrap().default_dpi(), 1);
    // Switching a step back on is setting a value.
    engine.execute(Command::SetDpi {
        step: 3,
        dpi: Some(400),
    });
    engine.execute(Command::SetDefaultDpi(3));
    assert_eq!(engine.draft(0).unwrap().default_dpi(), 3);
}

#[test]
fn dpi_values_snap_to_what_the_sensor_accepts() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    for (asked, got) in [(1234, 1230), (5, 100), (60000, 44000)] {
        engine.execute(Command::SetDpi {
            step: 0,
            dpi: Some(asked),
        });
        assert_eq!(dpis(&engine, 0)[0], got);
    }
}

#[test]
fn only_the_mouses_own_buttons_can_be_bound() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    let key = Binding::Key {
        modifiers: 0,
        key: 0x2c,
    };
    engine.execute(Command::SetButton {
        button: 5,
        binding: key,
    });
    engine.execute(Command::SetButton {
        button: 6,
        binding: key,
    });
    engine.execute(Command::SetButton {
        button: 3,
        binding: Binding::Mouse(40),
    });
    let p = engine.draft(0).unwrap();
    assert_eq!(p.button(5), key);
    assert_eq!(p.button(6), Binding::Unassigned);
    assert_eq!(p.button(3), Binding::Mouse(4));
    assert_eq!(p.button(0), Binding::Mouse(1));
}

#[test]
fn revert_drops_every_unsaved_change() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SelectSlot(1));
    engine.execute(Command::CreateProfile(ProfileSource::Slot(0)));
    assert!(engine.slot_dirty(0) && engine.slot_dirty(1));
    engine.execute(Command::Revert);
    assert!(!engine.is_dirty());
    assert!(engine.draft(0).is_none() && engine.draft(1).is_none());
}

#[test]
fn clearing_the_profile_in_use_switches_to_another() {
    let (mut engine, mouse) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SelectSlot(1));
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SetDpi {
        step: 0,
        dpi: Some(400),
    });
    run(&mut engine, Command::Save);
    // Saving with the factory profile in use switched to the selected slot.
    assert_eq!(mouse.lock().unwrap().current, 2);

    run(&mut engine, Command::ClearProfile);
    run(&mut engine, Command::Save);
    assert_eq!(engine.error(), None);
    let fake = mouse.lock().unwrap();
    let listed: Vec<u16> = parse_directory(&fake.sector(DIRECTORY_SECTOR))
        .iter()
        .map(|e| e.sector)
        .collect();
    assert_eq!(listed, [1]);
    assert_eq!(fake.current, 1);
    drop(fake);
    assert!(engine.mouse().unwrap().slots[1].profile.is_none());
}

#[test]
fn activate_switches_the_mouse_to_a_saved_profile_only() {
    let (mut engine, mouse) = loaded();
    run(&mut engine, Command::Activate);
    assert_eq!(mouse.lock().unwrap().current, FACTORY_SECTOR);
    mouse.lock().unwrap().mode = 2;
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    run(&mut engine, Command::Save);
    run(&mut engine, Command::Activate);
    let fake = mouse.lock().unwrap();
    assert_eq!((fake.current, fake.mode), (1, 1));
}

#[test]
fn a_profile_name_and_enabled_flag_are_saved() {
    let (mut engine, mouse) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SetName("  Work  ".to_owned()));
    engine.execute(Command::SetEnabled(false));
    engine.execute(Command::SetButton {
        button: 5,
        binding: Binding::Special(Special::DpiShift),
    });
    run(&mut engine, Command::Save);
    assert_eq!(engine.draft(0).unwrap().name(), "Work");
    assert!(!engine.draft_enabled(0));
    let entries = parse_directory(&mouse.lock().unwrap().sector(DIRECTORY_SECTOR));
    assert!(!entries[0].enabled);
}

#[test]
fn an_unknown_profile_format_is_reported_not_edited() {
    let mut fake = FakeMouse::new();
    fake.format = 8;
    let (engine, _) = engine_with(fake);
    assert!(engine.mouse().is_none());
    assert!(engine.error().unwrap().contains("format 8"));
}

#[test]
fn without_mice_the_problems_are_shown() {
    let discover: Discover = Box::new(|| Discovery {
        nodes: Vec::new(),
        problems: vec!["No permission".to_owned()],
    });
    let mut engine = Engine::new(discover, Arc::new(|| {}));
    wait_until(&mut engine, |e| e.busy().is_none());
    assert!(engine.mice().is_empty());
    assert_eq!(engine.problems(), ["No permission"]);
    // Commands about a profile do nothing without a mouse.
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::Save);
    assert!(engine.busy().is_none() && engine.draft(0).is_none());
}

#[test]
fn a_briefly_rejected_request_is_sent_again() {
    let mut fake = FakeMouse::new();
    fake.rejects = 4;
    let (engine, mouse) = engine_with(fake);
    assert!(engine.mouse().is_some(), "error: {:?}", engine.error());
    assert!(engine.problems().is_empty(), "{:?}", engine.problems());
    assert_eq!(mouse.lock().unwrap().rejects, 0);
}

#[test]
fn a_request_that_stays_rejected_is_reported_as_a_failed_send() {
    let mut fake = FakeMouse::new();
    fake.rejects = usize::MAX;
    let (engine, mouse) = engine_with(fake);
    assert!(engine.mouse().is_none());
    assert!(
        engine.problems()[0].starts_with("fake: sending a request failed: "),
        "{:?}",
        engine.problems()
    );
    // Five tries of the first request, then it gives up.
    assert_eq!(usize::MAX - mouse.lock().unwrap().rejects, 5);
}

#[test]
fn commands_wait_while_the_mouse_is_busy() {
    let (mut engine, _) = loaded();
    engine.execute(Command::Rescan);
    engine.execute(Command::SelectSlot(3));
    assert_eq!(engine.busy(), Some(Busy::Scanning));
    wait_until(&mut engine, |e| e.busy().is_none());
    assert_eq!(engine.selected_slot(), 0);
}

#[test]
fn the_light_can_be_changed_but_not_to_an_unknown_effect() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    let red = Lighting::Static {
        colour: [255, 0, 0],
    };
    engine.execute(Command::SetLighting(red));
    engine.execute(Command::SetLighting(Lighting::Other([0x15; 11])));
    assert_eq!(engine.draft(0).unwrap().lighting(0), red);
    run(&mut engine, Command::Save);
    assert_eq!(engine.draft(0).unwrap().lighting(0), red);
}

#[test]
fn a_g305_is_read_and_edited_through_its_older_features() {
    let (mut engine, mouse) = engine_with(FakeMouse::g305());
    let state = engine.mouse().expect("the G305 loads");
    assert_eq!(state.slots.len(), 1);
    assert_eq!(state.battery, Some(90));
    // 0x8070 without a logo zone: nothing to edit.
    assert_eq!(state.lighting, None);
    let ranges = state.dpi_ranges.clone().unwrap();
    assert_eq!((ranges.min(), ranges.max()), (200, 12000));
    assert_eq!(
        state.report_rates,
        [(RateSlot::Single, vec![1000, 500, 250, 125])]
    );

    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    assert_eq!(dpis(&engine, 0), [400, 800, 1600, 3200, 0]);
    engine.execute(Command::SetDpi {
        step: 4,
        dpi: Some(6423),
    });
    engine.execute(Command::SetReportRate {
        slot: RateSlot::Single,
        hz: 500,
    });
    // Neither a rate the G305 lacks nor a slot it does not have.
    engine.execute(Command::SetReportRate {
        slot: RateSlot::Single,
        hz: 8000,
    });
    engine.execute(Command::SetReportRate {
        slot: RateSlot::Wireless,
        hz: 125,
    });
    engine.execute(Command::SetLighting(Lighting::Off));
    run(&mut engine, Command::Save);

    assert_eq!(engine.error(), None);
    assert_eq!(dpis(&engine, 0), [400, 800, 1600, 3200, 6400]);
    let p = engine.draft(0).unwrap();
    assert_eq!(p.report_rate_hz(RateSlot::Single), Some(500));
    // The lighting block was left as it was.
    assert_eq!(p.to_sector()[208..252], hex(G305_FACTORY)[208..252]);
    assert_eq!(mouse.lock().unwrap().current, 1);
}

#[test]
fn identifying_highlights_pressed_buttons_and_allows_edits_meanwhile() {
    let (mut engine, mouse) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::StartIdentify);
    assert_eq!(engine.busy(), Some(Busy::Identifying));
    wait_until(&mut engine, |_| mouse.lock().unwrap().spying);

    mouse.lock().unwrap().spy_events.push_back([0x00, 0x20]);
    wait_until(&mut engine, |e| e.held_buttons() == [5]);
    assert_eq!(engine.last_pressed(), Some(5));
    mouse.lock().unwrap().spy_events.push_back([0x00, 0x00]);
    wait_until(&mut engine, |e| e.held_buttons().is_empty());
    assert_eq!(engine.last_pressed(), Some(5));

    // Edits work; saving waits until identifying ends.
    engine.execute(Command::SetButton {
        button: 5,
        binding: Binding::Mouse(3),
    });
    assert_eq!(engine.draft(0).unwrap().button(5), Binding::Mouse(3));
    engine.execute(Command::Save);
    assert_eq!(engine.busy(), Some(Busy::Identifying));

    engine.execute(Command::StopIdentify);
    wait_until(&mut engine, |e| e.busy().is_none());
    assert!(!mouse.lock().unwrap().spying);
    assert_eq!(engine.error(), None);
    assert_eq!(engine.last_pressed(), None);
    assert!(engine.is_dirty());
}

#[test]
fn closing_the_app_while_identifying_stops_the_mouses_reporting() {
    let (mut engine, mouse) = loaded();
    engine.execute(Command::StartIdentify);
    wait_until(&mut engine, |_| mouse.lock().unwrap().spying);
    drop(engine);
    let start = Instant::now();
    while mouse.lock().unwrap().spying {
        assert!(start.elapsed() < TIMEOUT, "reporting was never stopped");
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_wired_g703_is_read_and_its_light_set_through_its_older_features() {
    let (mut engine, mouse) = engine_with(FakeMouse::g703());
    let state = engine.mouse().expect("the G703 loads");
    assert_eq!(state.name, "G703 LIGHTSPEED Wireless Gaming Mouse");
    assert_eq!(state.battery, Some(45));
    assert_eq!(
        state.lighting,
        Some(Light {
            feature: LightingFeature::ColourLed,
            slot: 0,
            effects: LightingFeature::ColourLed.default_effects(),
        })
    );

    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    let red = Lighting::Static {
        colour: [255, 0, 0],
    };
    engine.execute(Command::SetLighting(red));
    // The two-colour wave needs feature 0x8071, which the G703 lacks.
    engine.execute(Command::SetLighting(Lighting::TwoColour {
        first: [0; 3],
        second: [255; 3],
        period_ms: 5000,
        brightness: 100,
    }));
    assert_eq!(engine.draft(0).unwrap().lighting(0), red);
    run(&mut engine, Command::Save);

    assert_eq!(engine.error(), None);
    let fake = mouse.lock().unwrap();
    assert_eq!(fake.written, [1, DIRECTORY_SECTOR]);
    assert!(sector_crc_ok(&fake.sector(1)));
    assert_eq!(fake.sector(1)[208..212], [0x01, 255, 0, 0]);
    assert_eq!(fake.current, 1);
    drop(fake);
    assert_eq!(engine.draft(0).unwrap().lighting(0), red);
}

#[test]
fn a_g502_x_plus_in_format_5_is_edited_but_keeps_its_lighting() {
    let (mut engine, mouse) = engine_with(FakeMouse::g502_x_plus());
    let state = engine.mouse().expect("the G502 X Plus loads");
    assert_eq!(state.memory.format, 5);
    // It has several RGB zones and its light is not where formats 6–7 keep
    // it, so none is offered.
    assert_eq!(state.lighting, None);

    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SetDpi {
        step: 0,
        dpi: Some(1000),
    });
    engine.execute(Command::SetLighting(Lighting::Off));
    run(&mut engine, Command::Save);

    assert_eq!(engine.error(), None);
    assert_eq!(dpis(&engine, 0)[0], 1000);
    let fake = mouse.lock().unwrap();
    assert!(sector_crc_ok(&fake.sector(1)));
    assert_eq!(fake.sector(1)[208..252], hex(G305_FACTORY)[208..252]);
    assert_eq!(fake.current, 1);
}

#[test]
fn a_g102_lightsync_gets_its_light_with_only_the_effects_it_lists() {
    let (mut engine, mouse) = engine_with(FakeMouse::g102());
    let state = engine.mouse().expect("the G102 loads");
    assert_eq!(state.memory.format, 4);
    let light = state.lighting.expect("its one RGB zone is offered");
    assert_eq!((light.feature, light.slot), (LightingFeature::Rgb, 0));

    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    assert_eq!(dpis(&engine, 0), [400, 800, 1600, 3200, 0]);
    let wave = Lighting::TwoColour {
        first: [255, 0, 0],
        second: [0, 0, 255],
        period_ms: 4000,
        brightness: 100,
    };
    engine.execute(Command::SetLighting(wave));
    assert_ne!(engine.draft(0).unwrap().lighting(0), wave);
    let orange = Lighting::Breathing {
        colour: [0x9f, 0x71, 0x00],
        period_ms: 5000,
        brightness: 44,
    };
    engine.execute(Command::SetLighting(orange));
    run(&mut engine, Command::Save);

    assert_eq!(engine.error(), None);
    let fake = mouse.lock().unwrap();
    assert!(sector_crc_ok(&fake.sector(1)));
    assert_eq!(fake.sector(1)[208..219], orange.to_bytes());
    assert_eq!(fake.current, 1);
}

fn report_of(engine: &mut Engine) -> String {
    run(engine, Command::MakeReport);
    assert_eq!(engine.error(), None);
    engine.report_text().expect("a report is open").to_owned()
}

#[test]
fn a_report_holds_identity_features_and_every_sector_but_no_unit_id() {
    let (mut engine, _) = loaded();
    let text = report_of(&mut engine);
    assert!(text.contains("name = G305 X SUPERLIGHT"));
    assert!(text.contains("hidpp = 4.2"));
    assert!(text.contains("model ids = 40bb 0000 0000"));
    assert!(text.contains("firmware 0 = RQM 70.01.B0012"));
    assert!(text.contains("\n06 8100 00 1\n"));
    assert!(text.contains("supported = yes"));
    assert!(text.contains("memory = format 7, 5 user profiles, 1 factory, 6 buttons"));
    for sector in [
        "0x0000 directory",
        "0x0005 user profile",
        "0x0100 factory directory (entries only)",
    ] {
        assert!(text.contains(sector), "{sector} missing");
    }
    assert!(text.contains("0x0101 factory profile"));
    // Only the factory directory's entries, up to the one that ends them.
    let rom = text
        .split("0x0100 factory directory (entries only)\n")
        .nth(1)
        .unwrap();
    assert_eq!(rom.lines().next(), Some("  000  01 01 01 ff ff ff ff ff"));
    assert!(text.contains("battery = 61 %"));
    // Neither in the decoded part nor in the recorded traffic.
    assert!(!text.contains("de ad be ef"));
    // The memory reads are left out of the traffic.
    assert!(!text.lines().any(|l| l.starts_with("> 11 01 06 5b")));
    assert!(text.lines().any(|l| l.starts_with("> 11 01 06 0b")));
}

#[test]
fn a_report_is_made_even_when_the_profile_format_is_unknown() {
    let mut fake = FakeMouse::new();
    fake.format = 9;
    let (mut engine, _) = engine_with(fake);
    assert!(engine.mouse().is_none());
    let text = report_of(&mut engine);
    assert!(text.contains("supported = no"));
    assert!(text.contains("format 9"));
    assert!(text.contains("0x0001 user profile"));
    assert!(text.contains("reading as the app does:"));
    assert!(!engine.report_names_blankable());
}

#[test]
fn a_report_leaves_out_profile_names_unless_asked() {
    let (mut engine, _) = loaded();
    engine.execute(Command::CreateProfile(ProfileSource::Factory));
    engine.execute(Command::SetName("Secret".into()));
    run(&mut engine, Command::Save);
    let secret = "53 00 65 00 63 00 72 00 65 00 74 00";
    assert!(engine.report_blank_names());
    assert!(!report_of(&mut engine).contains(secret));
    engine.execute(Command::SetReportBlankNames(false));
    assert!(engine.report_text().unwrap().contains(secret));
    engine.execute(Command::CloseReport);
    assert_eq!(engine.report_text(), None);
}

#[test]
fn a_mouse_without_device_info_still_gets_a_report() {
    let (mut engine, _) = engine_with(FakeMouse::g305());
    let text = report_of(&mut engine);
    assert!(text.contains("none (no feature 0x0003)"));
    assert!(text.contains("format 3"));
    assert_eq!(
        engine.report_file_name(),
        "cheese-report-g305-x-superlight.txt"
    );
}

#[test]
fn a_report_is_saved_to_the_chosen_file() {
    let (mut engine, _) = loaded();
    let text = report_of(&mut engine);
    let dir = std::env::temp_dir().join(format!("cheese-report-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("report.txt");
    run(&mut engine, Command::SaveReport(path.clone()));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert!(engine.report_notice().unwrap().starts_with("Saved to"));
    run(
        &mut engine,
        Command::SaveReport(dir.join("missing").join("report.txt")),
    );
    assert!(engine.report_notice().unwrap().starts_with("Saving failed"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn no_report_is_made_while_identifying_buttons() {
    let (mut engine, _) = loaded();
    engine.execute(Command::StartIdentify);
    engine.execute(Command::MakeReport);
    assert_eq!(engine.busy(), Some(Busy::Identifying));
    run(&mut engine, Command::StopIdentify);
    assert_eq!(engine.report_text(), None);
}
