//! The log file in the settings folder. Release builds have no console on
//! Windows, so panics and startup failures are only visible here.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_FILE_NAME: &str = "log.txt";

/// Past this size the log starts over, so it never grows without bound.
const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Appends `text` with a timestamp to the log in `settings_dir`. Failing to
/// write the log is ignored: there is nowhere left to report it.
pub fn append(settings_dir: &Path, text: &str) {
    let _ = fs::create_dir_all(settings_dir);
    let path = settings_dir.join(LOG_FILE_NAME);
    let too_big = fs::metadata(&path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);
    let file = OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(&path);
    if let Ok(mut file) = file {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let _ = writeln!(
            file,
            "[{secs}] {} {}: {text}",
            super::platform::APP_NAME,
            env!("CARGO_PKG_VERSION")
        );
    }
}
