//! The DPI values a sensor accepts, from feature 0x2202 (extended adjustable
//! DPI), function "get sensor DPI list".
//!
//! The device sends a byte stream across several pages: big-endian u16
//! values, where a value with the top three bits set (`0xE000 | step`) means
//! "from the previous value up to the next one in steps of `step`", and 0
//! ends the list. The G305 X sends 100, step 1, 200, step 2, 500, ...

/// Marker bits of a step entry in the DPI list.
const STEP_MARKER: u16 = 0xe000;

/// A run of accepted DPI values: `start`, `start + step`, ... up to `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DpiRange {
    pub start: u16,
    pub end: u16,
    pub step: u16,
}

/// All DPI values a sensor accepts, in increasing order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DpiRanges {
    /// Runs and single values (a single value is a run with `start == end`).
    pub ranges: Vec<DpiRange>,
}

impl DpiRanges {
    /// Parses the concatenated payloads of the list pages. Returns `None` if
    /// the list holds no value at all. Stops at the first 0.
    pub fn parse(stream: &[u8]) -> Option<Self> {
        let words: Vec<u16> = stream
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .take_while(|&w| w != 0)
            .collect();
        let mut ranges = Vec::new();
        let mut i = 0;
        while i < words.len() {
            let value = words[i];
            if value & STEP_MARKER == STEP_MARKER {
                // A step with no value before it; skip it.
                i += 1;
                continue;
            }
            let step_end = words
                .get(i + 1)
                .filter(|&&w| w & STEP_MARKER == STEP_MARKER)
                .zip(words.get(i + 2));
            match step_end {
                Some((&step, &end)) if end & STEP_MARKER != STEP_MARKER && end > value => {
                    let step = (step & !STEP_MARKER).max(1);
                    ranges.push(DpiRange {
                        start: value,
                        end,
                        step,
                    });
                    // The end value may start the next run.
                    i += 2;
                }
                _ => {
                    ranges.push(DpiRange {
                        start: value,
                        end: value,
                        step: 1,
                    });
                    i += 1;
                }
            }
        }
        // A run's end that also starts the next run would appear twice as a
        // single value otherwise; merge runs so lookups stay simple.
        ranges.dedup_by(|b, a| b.start == a.end && b.start == b.end);
        (!ranges.is_empty()).then_some(Self { ranges })
    }

    /// The lowest accepted value.
    pub fn min(&self) -> u16 {
        self.ranges.first().map_or(0, |r| r.start)
    }

    /// The highest accepted value.
    pub fn max(&self) -> u16 {
        self.ranges.last().map_or(0, |r| r.end)
    }

    /// The accepted value nearest to `dpi` (the lower one on a tie).
    pub fn snap(&self, dpi: u16) -> u16 {
        let mut best = self.min();
        for r in &self.ranges {
            let candidate = if dpi <= r.start {
                r.start
            } else if dpi >= r.end {
                r.end
            } else {
                let below = r.start + (dpi - r.start) / r.step * r.step;
                let above = (below + r.step).min(r.end);
                if dpi - below <= above - dpi {
                    below
                } else {
                    above
                }
            };
            if candidate.abs_diff(dpi) < best.abs_diff(dpi) {
                best = candidate;
            }
        }
        best
    }

    /// The step size at `dpi`, for a slider or drag value.
    pub fn step_at(&self, dpi: u16) -> u16 {
        self.ranges
            .iter()
            .find(|r| dpi >= r.start && dpi < r.end)
            .map_or(1, |r| r.step)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list the G305 X Superlight sends, its three pages joined.
    const G305X: &str =
        "0064e00100c8e00201f4e00503e8e00a07d0e0141388e0322710e0644e20e07d7d00e0c8abe00000";

    fn g305x() -> DpiRanges {
        let bytes: Vec<u8> = (0..G305X.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&G305X[i..i + 2], 16).unwrap())
            .collect();
        DpiRanges::parse(&bytes).unwrap()
    }

    #[test]
    fn the_g305x_list_becomes_runs_from_100_to_44000() {
        let ranges = g305x();
        assert_eq!(ranges.min(), 100);
        assert_eq!(ranges.max(), 44000);
        assert_eq!(
            ranges.ranges[0],
            DpiRange {
                start: 100,
                end: 200,
                step: 1
            }
        );
        assert_eq!(ranges.ranges.len(), 9);
    }

    #[test]
    fn values_snap_to_the_nearest_accepted_step() {
        let ranges = g305x();
        assert_eq!(ranges.snap(150), 150);
        assert_eq!(ranges.snap(802), 800);
        assert_eq!(ranges.snap(1507), 1510);
        assert_eq!(ranges.snap(10), 100);
        assert_eq!(ranges.snap(60000), 44000);
        assert_eq!(ranges.step_at(800), 5);
        assert_eq!(ranges.step_at(1500), 10);
    }

    #[test]
    fn an_empty_or_garbled_list_gives_nothing() {
        assert_eq!(DpiRanges::parse(&[]), None);
        assert_eq!(DpiRanges::parse(&[0, 0, 3, 0x20]), None);
        assert_eq!(DpiRanges::parse(&[0xe0, 0x01]), None);
    }

    #[test]
    fn a_list_of_single_values_is_accepted() {
        let ranges = DpiRanges::parse(&[0x01, 0x90, 0x03, 0x20, 0x06, 0x40]).unwrap();
        assert_eq!(ranges.snap(700), 800);
        assert_eq!(ranges.max(), 1600);
    }
}
