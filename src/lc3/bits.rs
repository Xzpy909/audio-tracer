//! Reading a packet. Numbers with a fixed size come from its end, and symbols from its start.

/// What comes after the end of a packet are zeros. At the end, [`Bits::is_fine`] tells if there were any.
pub struct Bits<'a> {
    data: &'a [u8],
    /// How many bits were read from the end.
    back: usize,
    /// How many bytes were read from the start.
    front: usize,
    low: u32,
    range: u32,
    damaged: bool,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut bits = Bits { data, back: 0, front: 0, low: 0, range: 0xff_ffff, damaged: false };
        for _ in 0..3 {
            bits.add_byte();
        }
        bits
    }

    pub fn flag(&mut self) -> bool {
        let byte = self.data.iter().rev().nth(self.back / 8).copied().unwrap_or(0);
        self.back += 1;
        byte >> ((self.back - 1) % 8) & 1 == 1
    }

    pub fn number(&mut self, count: u32) -> usize {
        (0..count).map(|i| usize::from(self.flag()) << i).sum()
    }

    /// Reads a symbol. The table tells where each one starts.
    pub fn symbol(&mut self, starts: &[u16; 17]) -> usize {
        let step = self.range >> 10;
        if self.low >= step << 10 {
            self.damaged = true;
        }
        if self.damaged {
            self.low = 0;
        }
        let symbol = starts.iter().rposition(|&start| self.low >= step * u32::from(start));
        let symbol = symbol.unwrap_or(0);
        let end = starts.get(symbol + 1).copied().unwrap_or(1024);
        self.low -= step * u32::from(starts[symbol]);
        self.range = step * u32::from(end - starts[symbol]);
        while self.range < 1 << 16 {
            self.add_byte();
            self.range <<= 8;
        }
        symbol
    }

    fn add_byte(&mut self) {
        let byte = self.data.get(self.front).copied().unwrap_or(0);
        self.low = (self.low << 8 | u32::from(byte)) & 0xff_ffff;
        self.front = (self.front + 1).min(self.data.len());
    }

    fn left(&self) -> isize {
        let used = 8 * self.front + self.back + 2 + self.range.leading_zeros() as usize;
        8 * self.data.len() as isize + 32 - used as isize
    }

    /// The bits that were not read yet.
    pub fn remaining(&self) -> usize {
        self.left().max(0) as usize
    }

    /// Whether nothing was read after the end, and all symbols were possible.
    pub fn is_fine(&self) -> bool {
        !self.damaged && self.left() >= 0
    }
}
