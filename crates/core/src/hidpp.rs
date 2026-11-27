//! HID++ 2.0 message framing: building requests and recognising the matching
//! response or error among everything the receiver sends.
//!
//! All requests use the long report (id 0x11, 20 bytes). Receivers and the
//! mice behind them accept it on the HID++ interface even for short payloads.

/// Report id of a HID++ short report (7 bytes).
pub const REPORT_SHORT: u8 = 0x10;
/// Report id of a HID++ long report (20 bytes).
pub const REPORT_LONG: u8 = 0x11;
/// Length of a long report including its id.
pub const LONG_LEN: usize = 20;
/// Bytes of parameters a long request carries.
pub const PARAMS_LEN: usize = LONG_LEN - 4;

/// Device index of a device connected directly (USB cable, Bluetooth), as
/// opposed to one behind a receiver (indices 1 to 6).
pub const DIRECT_DEVICE: u8 = 0xff;

/// Feature ids this app uses.
pub mod feature {
    pub const ROOT: u16 = 0x0000;
    /// Lists every feature the device has (for the mouse report).
    pub const FEATURE_SET: u16 = 0x0001;
    /// Model ids and firmware versions (for the mouse report). Its function
    /// 0 also returns a per-unit id, which the report leaves out.
    pub const DEVICE_INFO: u16 = 0x0003;
    pub const DEVICE_NAME: u16 = 0x0005;
    /// Battery level on older mice (G305).
    pub const BATTERY_STATUS: u16 = 0x1000;
    /// Battery as a voltage on older Lightspeed mice (G703).
    pub const BATTERY_VOLTAGE: u16 = 0x1001;
    pub const UNIFIED_BATTERY: u16 = 0x1004;
    /// DPI list on older mice (G305).
    pub const ADJUSTABLE_DPI: u16 = 0x2201;
    pub const EXTENDED_ADJUSTABLE_DPI: u16 = 0x2202;
    /// Report rates on older mice (G305).
    pub const REPORT_RATE: u16 = 0x8060;
    pub const EXTENDED_REPORT_RATE: u16 = 0x8061;
    /// Lighting on older mice (G703).
    pub const COLOR_LED_EFFECTS: u16 = 0x8070;
    /// Where a 0x8070 zone is (from its zone info): the logo. The G305's
    /// only zone, the DPI indicator, has no location of its own.
    pub const LED_LOCATION_LOGO: u16 = 0x0002;
    /// RGB lighting; mice without it or 0x8070 (the G305) have only a DPI
    /// indicator.
    pub const RGB_EFFECTS: u16 = 0x8071;
    pub const ONBOARD_PROFILES: u16 = 0x8100;
    /// Reports physical button presses (used to identify buttons).
    pub const BUTTON_SPY: u16 = 0x8110;
}

/// One HID++ 2.0 request: function `function` (0 to 15) of the feature at
/// `feature_index` on device `device`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub device: u8,
    pub feature_index: u8,
    pub function: u8,
    /// Identifies this app's requests among other software's (1 to 15).
    pub software_id: u8,
    pub params: Vec<u8>,
}

impl Request {
    /// The long report to send. Parameters past 16 bytes are cut off.
    pub fn to_report(&self) -> [u8; LONG_LEN] {
        let mut report = [0u8; LONG_LEN];
        report[0] = REPORT_LONG;
        report[1] = self.device;
        report[2] = self.feature_index;
        report[3] = (self.function << 4) | (self.software_id & 0x0f);
        let n = self.params.len().min(PARAMS_LEN);
        report[4..4 + n].copy_from_slice(&self.params[..n]);
        report
    }

    /// What `report` says about this request: `None` when it is about
    /// something else (a notification, another program's request).
    pub fn match_reply(&self, report: &[u8]) -> Option<Reply> {
        if report.len() < 7
            || !matches!(report[0], REPORT_SHORT | REPORT_LONG)
            || report[1] != self.device
        {
            return None;
        }
        let function_byte = (self.function << 4) | (self.software_id & 0x0f);
        // HID++ 2.0 error: 0xff, feature index, function byte, error code.
        if report[2] == 0xff && report[3] == self.feature_index && report[4] == function_byte {
            return Some(Reply::Error(report[5]));
        }
        // HID++ 1.0 error, sent by receivers for requests to an index they
        // do not understand: 0x8f, sub id, address, error code.
        if report[2] == 0x8f && report[3] == self.feature_index && report[4] == function_byte {
            return Some(Reply::Error(report[5]));
        }
        if report[2] == self.feature_index && report[3] == function_byte {
            return Some(Reply::Data(report[4..].to_vec()));
        }
        None
    }
}

/// The device's answer to a [`Request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The parameters of the response (16 bytes for a long report).
    Data(Vec<u8>),
    /// A HID++ error code; see [`error_text`].
    Error(u8),
}

/// A plain description of a HID++ error code.
pub fn error_text(code: u8) -> &'static str {
    match code {
        0x01 => "unknown request",
        0x02 => "invalid argument",
        0x03 => "value out of range",
        0x04 => "hardware error",
        0x05 => "not allowed now",
        0x06 => "invalid feature index",
        0x07 => "invalid function",
        0x08 => "device busy",
        0x09 => "device not connected",
        0x0a => "unsupported",
        _ => "unknown error",
    }
}

/// The buttons (0-based, in profile order) held down according to a
/// button-spy (0x8110) event's parameters: a 16-bit mask, bit 0 for the
/// first button. The byte order is taken from whichever reading names only
/// buttons the mouse has, big-endian when both do.
pub fn spy_buttons(params: &[u8], button_count: usize) -> Vec<usize> {
    let [a, b] = [
        params.first().copied().unwrap_or(0),
        params.get(1).copied().unwrap_or(0),
    ];
    let fits = |mask: u16| button_count >= 16 || mask >> button_count == 0;
    let big = u16::from_be_bytes([a, b]);
    let little = u16::from_le_bytes([a, b]);
    let mask = if fits(big) || !fits(little) {
        big
    } else {
        little
    };
    (0..button_count.min(16))
        .filter(|bit| mask & (1 << bit) != 0)
        .collect()
}

/// Whether a HID report descriptor declares HID++ long reports, so the
/// interface it belongs to is the one that talks HID++.
pub fn descriptor_has_hidpp(descriptor: &[u8]) -> bool {
    // Report id item (0x85) with value 0x11, inside a vendor usage page.
    let long_report = descriptor.windows(2).any(|w| w == [0x85, REPORT_LONG]);
    let vendor_page = descriptor.windows(3).any(|w| w == [0x06, 0x00, 0xff]);
    long_report && vendor_page
}

/// The charge in percent of a mouse that reports its battery as a voltage
/// (feature 0x1001, millivolts big-endian), estimated along the discharge
/// curve Solaar uses for the same feature.
pub fn battery_percent_from_millivolts(millivolts: u16) -> u8 {
    const CURVE: [(u16, u8); 13] = [
        (4186, 100),
        (4067, 90),
        (3989, 80),
        (3922, 70),
        (3859, 60),
        (3811, 50),
        (3778, 40),
        (3751, 30),
        (3717, 20),
        (3671, 10),
        (3646, 5),
        (3579, 2),
        (3500, 0),
    ];
    if millivolts >= CURVE[0].0 {
        return 100;
    }
    for pair in CURVE.windows(2) {
        let ((high_mv, high), (low_mv, low)) = (pair[0], pair[1]);
        if millivolts >= low_mv {
            let span = u32::from(high - low) * u32::from(millivolts - low_mv);
            return low + (span / u32::from(high_mv - low_mv)) as u8;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            device: 1,
            feature_index: 0x0f,
            function: 5,
            software_id: 0x0a,
            params: vec![0x01, 0x01, 0x00, 0x10],
        }
    }

    #[test]
    fn a_request_becomes_a_long_report() {
        let report = request().to_report();
        assert_eq!(&report[..8], &[0x11, 1, 0x0f, 0x5a, 1, 1, 0, 0x10]);
        assert!(report[8..].iter().all(|&b| b == 0));
    }

    #[test]
    fn the_matching_response_carries_its_parameters() {
        let mut report = vec![0x11, 1, 0x0f, 0x5a];
        report.extend_from_slice(&[7; 16]);
        assert_eq!(
            request().match_reply(&report),
            Some(Reply::Data(vec![7; 16]))
        );
    }

    #[test]
    fn errors_in_both_protocol_versions_are_recognised() {
        let v2 = [0x11, 1, 0xff, 0x0f, 0x5a, 0x02, 0, 0];
        let v1 = [0x10, 1, 0x8f, 0x0f, 0x5a, 0x09, 0];
        assert_eq!(request().match_reply(&v2), Some(Reply::Error(2)));
        assert_eq!(request().match_reply(&v1), Some(Reply::Error(9)));
    }

    #[test]
    fn reports_about_other_requests_are_ignored() {
        let other_device = [0x11, 2, 0x0f, 0x5a, 0, 0, 0];
        let other_software = [0x11, 1, 0x0f, 0x51, 0, 0, 0];
        let too_short = [0x11, 1, 0x0f];
        for report in [&other_device[..], &other_software, &too_short] {
            assert_eq!(request().match_reply(report), None);
        }
    }

    #[test]
    fn spied_buttons_are_read_in_either_byte_order() {
        assert_eq!(spy_buttons(&[0x00, 0x01], 6), [0]);
        assert_eq!(spy_buttons(&[0x00, 0x21], 6), [0, 5]);
        // Little-endian: [0x01, 0x00] read big-endian would be button 9.
        assert_eq!(spy_buttons(&[0x01, 0x00], 6), [0]);
        assert_eq!(spy_buttons(&[0x00, 0x00], 6), []);
        assert_eq!(spy_buttons(&[], 6), []);
    }

    #[test]
    fn a_battery_voltage_becomes_a_percentage() {
        assert_eq!(battery_percent_from_millivolts(4200), 100);
        assert_eq!(battery_percent_from_millivolts(3811), 50);
        // Halfway between 3811 mV (50%) and 3778 mV (40%), rounded down.
        assert_eq!(battery_percent_from_millivolts(3795), 45);
        assert_eq!(battery_percent_from_millivolts(3500), 0);
        assert_eq!(battery_percent_from_millivolts(3000), 0);
    }

    #[test]
    fn hidpp_interfaces_are_told_from_others_by_their_descriptor() {
        let hidpp = [0x06, 0x00, 0xff, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x11];
        let mouse = [0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x02];
        assert!(descriptor_has_hidpp(&hidpp));
        assert!(!descriptor_has_hidpp(&mouse));
    }
}
