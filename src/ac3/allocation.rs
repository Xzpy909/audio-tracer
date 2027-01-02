//! Finds out how many bits each line has. The encoder does the same, so it is not stored.

use super::tables::*;

/// Settings for all channels of a block.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settings {
    pub slow_decay: i32,
    pub fast_decay: i32,
    pub slow_gain: i32,
    pub knee: i32,
    pub floor: i32,
}

impl Settings {
    /// Looks up the settings for the numbers in the stream.
    pub fn new(
        slow_decay: usize,
        fast_decay: usize,
        gain: usize,
        knee: usize,
        floor: usize,
    ) -> Self {
        Settings {
            slow_decay: SLOW_DECAY[slow_decay],
            fast_decay: FAST_DECAY[fast_decay],
            slow_gain: SLOW_GAIN[gain],
            knee: KNEE[knee],
            floor: FLOOR[floor],
        }
    }
}

/// A correction for some bands: how many bands to go on first, how many to change, and by how much.
pub(super) type Correction = (u8, u8, i32);

/// Settings for one channel.
#[derive(Clone, Debug)]
pub(super) struct ChannelSettings {
    /// The lines from the first one, up to the last.
    pub start: usize,
    pub end: usize,
    pub fast_gain: i32,
    pub offset: i32,
    /// Where the fast and the slow curve start, for coupling channels.
    pub leaks: (i32, i32),
    pub is_low_frequency: bool,
    pub corrections: Vec<Correction>,
}

/// Writes for each line how much it is above the mask, as an index for the tables.
pub(super) fn allocate(
    settings: &Settings,
    channel: &ChannelSettings,
    (rate, halvings): (usize, u32),
    exponents: &[u8; 256],
    result: &mut [u8; 256],
) {
    // With lower sample rates, the bands are closer to each other
    let slow_decay = settings.slow_decay >> halvings;
    let fast_decay = settings.fast_decay >> halvings;
    let (start, end) = (channel.start, channel.end);
    if start >= end {
        return;
    }
    let first = BANDS.partition_point(|&band| usize::from(band) <= start) - 1;
    let last = BANDS.partition_point(|&band| usize::from(band) < end);
    let lines =
        |band: usize| usize::from(BANDS[band]).max(start)..usize::from(BANDS[band + 1]).min(end);
    let size = |line: usize| 3072 - (i32::from(exponents[line]) << 7);

    // The loudness of each band. One more is there for a look at the next band.
    let mut loudness = [0; 51];
    for (band, loudness) in loudness.iter_mut().enumerate().take(last).skip(first) {
        let sizes = lines(band).map(size);
        *loudness = sizes
            .reduce(|sum, size| {
                let difference = (sum - size).unsigned_abs() as usize / 2;
                sum.max(size) + i32::from(LOG_ADD[difference.min(255)])
            })
            .unwrap_or(0);
    }

    // How much each band hides the ones above it
    let mut mask = [0; 50];
    let (mut fast, mut slow) = channel.leaks;
    let mut band = first;
    if first == 0 {
        // The lowest bands are more careful with single tones.
        let mut low = 0;
        let mut starting = true;
        while band < last.min(22) {
            // The last band of the low frequency channel has no next one.
            let is_last = channel.is_low_frequency && band == 6;
            let (this, next) = (loudness[band], loudness[band + 1]);
            if !is_last {
                low = compensation(low, this, next, band);
            }
            if starting {
                fast = this - channel.fast_gain;
                slow = this - settings.slow_gain;
                mask[band] = fast - low;
                if (band >= 2 && this <= next) || band == 6 {
                    starting = false;
                }
            } else {
                fast = (fast - fast_decay).max(this - channel.fast_gain);
                slow = (slow - slow_decay).max(this - settings.slow_gain);
                mask[band] = (fast - low).max(slow);
            }
            band += 1;
        }
    }
    for band in band..last {
        fast = (fast - fast_decay).max(loudness[band] - channel.fast_gain);
        slow = (slow - slow_decay).max(loudness[band] - settings.slow_gain);
        mask[band] = fast.max(slow);
    }
    for band in first..last {
        if loudness[band] < settings.knee {
            mask[band] += (settings.knee - loudness[band]) >> 2;
        }
        mask[band] = mask[band].max(i32::from(HEARING[rate][band >> halvings]));
    }
    let mut band = 0;
    for &(skip, count, change) in &channel.corrections {
        band += usize::from(skip);
        for _ in 0..count {
            if let Some(mask) = mask.get_mut(band) {
                *mask += change;
            }
            band += 1;
        }
    }

    for (band, mask) in mask.iter().enumerate().take(last).skip(first) {
        let level = (mask - channel.offset - settings.floor).max(0) & 0x1fe0;
        let level = level + settings.floor;
        for line in lines(band) {
            result[line] = ((size(line) - level) >> 5).clamp(0, 63) as u8;
        }
    }
}

/// How much less a low band hides, if a louder one comes next.
fn compensation(last: i32, this: i32, next: i32, band: usize) -> i32 {
    match band {
        0..=19 if this + 256 == next => {
            if band < 7 {
                384
            } else {
                320
            }
        }
        0..=19 if this > next => (last - 64).max(0),
        0..=19 => last,
        _ => (last - 128).max(0),
    }
}
