//! Names of the HID keyboard and consumer-control usages a button can send.

/// Keyboard keys offered for a binding: (HID keyboard usage, name).
pub const KEYS: &[(u8, &str)] = &[
    (0x04, "A"),
    (0x05, "B"),
    (0x06, "C"),
    (0x07, "D"),
    (0x08, "E"),
    (0x09, "F"),
    (0x0a, "G"),
    (0x0b, "H"),
    (0x0c, "I"),
    (0x0d, "J"),
    (0x0e, "K"),
    (0x0f, "L"),
    (0x10, "M"),
    (0x11, "N"),
    (0x12, "O"),
    (0x13, "P"),
    (0x14, "Q"),
    (0x15, "R"),
    (0x16, "S"),
    (0x17, "T"),
    (0x18, "U"),
    (0x19, "V"),
    (0x1a, "W"),
    (0x1b, "X"),
    (0x1c, "Y"),
    (0x1d, "Z"),
    (0x1e, "1"),
    (0x1f, "2"),
    (0x20, "3"),
    (0x21, "4"),
    (0x22, "5"),
    (0x23, "6"),
    (0x24, "7"),
    (0x25, "8"),
    (0x26, "9"),
    (0x27, "0"),
    (0x28, "Enter"),
    (0x29, "Escape"),
    (0x2a, "Backspace"),
    (0x2b, "Tab"),
    (0x2c, "Space"),
    (0x2d, "-"),
    (0x2e, "="),
    (0x2f, "["),
    (0x30, "]"),
    (0x31, "\\"),
    (0x33, ";"),
    (0x34, "'"),
    (0x35, "`"),
    (0x36, ","),
    (0x37, "."),
    (0x38, "/"),
    (0x39, "Caps Lock"),
    (0x3a, "F1"),
    (0x3b, "F2"),
    (0x3c, "F3"),
    (0x3d, "F4"),
    (0x3e, "F5"),
    (0x3f, "F6"),
    (0x40, "F7"),
    (0x41, "F8"),
    (0x42, "F9"),
    (0x43, "F10"),
    (0x44, "F11"),
    (0x45, "F12"),
    (0x46, "Print Screen"),
    (0x47, "Scroll Lock"),
    (0x48, "Pause"),
    (0x49, "Insert"),
    (0x4a, "Home"),
    (0x4b, "Page Up"),
    (0x4c, "Delete"),
    (0x4d, "End"),
    (0x4e, "Page Down"),
    (0x4f, "Right"),
    (0x50, "Left"),
    (0x51, "Down"),
    (0x52, "Up"),
    (0x65, "Menu"),
    (0x68, "F13"),
    (0x69, "F14"),
    (0x6a, "F15"),
    (0x6b, "F16"),
    (0x6c, "F17"),
    (0x6d, "F18"),
    (0x6e, "F19"),
    (0x6f, "F20"),
    (0x70, "F21"),
    (0x71, "F22"),
    (0x72, "F23"),
    (0x73, "F24"),
];

/// Consumer-control usages offered for a binding: (usage, name).
pub const CONSUMER: &[(u16, &str)] = &[
    (0x00cd, "Play / Pause"),
    (0x00b5, "Next track"),
    (0x00b6, "Previous track"),
    (0x00b7, "Stop"),
    (0x00e2, "Mute"),
    (0x00e9, "Volume up"),
    (0x00ea, "Volume down"),
    (0x006f, "Brightness up"),
    (0x0070, "Brightness down"),
    (0x0192, "Calculator"),
    (0x0194, "File browser"),
    (0x018a, "Mail"),
    (0x0196, "Web browser"),
    (0x0221, "Search"),
    (0x0223, "Browser home"),
    (0x0224, "Browser back"),
    (0x0225, "Browser forward"),
    (0x0227, "Browser refresh"),
    (0x022d, "Zoom in"),
    (0x022e, "Zoom out"),
];

/// Name of keyboard usage `key`, or its number when it has none here.
pub fn key_name(key: u8) -> String {
    KEYS.iter().find(|(usage, _)| *usage == key).map_or_else(
        || format!("Key 0x{key:02x}"),
        |(_, name)| (*name).to_owned(),
    )
}

/// Name of consumer usage `usage`, or its number when it has none here.
pub fn consumer_name(usage: u16) -> String {
    CONSUMER.iter().find(|(u, _)| *u == usage).map_or_else(
        || format!("Media 0x{usage:04x}"),
        |(_, name)| (*name).to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_usages_have_names_and_unknown_ones_their_number() {
        assert_eq!(key_name(0x04), "A");
        assert_eq!(key_name(0xe8), "Key 0xe8");
        assert_eq!(consumer_name(0x00cd), "Play / Pause");
        assert_eq!(consumer_name(0x0001), "Media 0x0001");
    }

    #[test]
    fn no_usage_is_listed_twice() {
        let mut keys: Vec<u8> = KEYS.iter().map(|k| k.0).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), KEYS.len());
        let mut media: Vec<u16> = CONSUMER.iter().map(|k| k.0).collect();
        media.sort_unstable();
        media.dedup();
        assert_eq!(media.len(), CONSUMER.len());
    }
}
