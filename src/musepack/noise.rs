//! Noise for bands where the file only says how loud it is.

/// Gives the same noise as the decoder of the Musepack project.
pub(super) struct Noise {
    /// Goes to the right, and gets a new bit at the top.
    down: u32,
    /// Goes to the left, and gets a new bit at the bottom.
    up: u32,
}

impl Noise {
    pub fn new() -> Self {
        Noise { down: 1, up: 1 }
    }

    /// The next sample, from -510 to 510.
    pub fn next(&mut self) -> i32 {
        let top = (self.down & 0xf5).count_ones() & 1;
        let bottom = (self.up >> 25 & 0x63).count_ones() & 1;
        self.down = self.down >> 1 | top << 31;
        self.up = self.up << 1 | bottom;
        let bytes = (self.down ^ self.up).to_be_bytes();
        bytes.iter().map(|&byte| i32::from(byte)).sum::<i32>() - 510
    }
}
