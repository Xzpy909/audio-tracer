//! Kinds of ADPCM for old sound cards, consoles and games. They go on from one packet to the next.

use super::{limit, CUT_OFF, DAMAGED, STEPS};
use crate::bits::BitReader;
use crate::error::Result;

/// What a channel knows from the samples before.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct State {
    pub last: i32,
    pub before: i32,
    /// The size of the steps, or its place in a table.
    pub step: i32,
}

/// How many steps of one eighth of their size a code goes up or down.
fn eighths(code: u8) -> i32 {
    let size = 2 * i32::from(code & 7) + 1;
    if code & 8 == 0 {
        size
    } else {
        -size
    }
}

impl State {
    pub fn yamaha(&mut self, code: u8) -> i32 {
        const GROWTH: [i32; 8] = [230, 230, 230, 230, 307, 409, 512, 614];
        let step = self.step.max(127);
        self.last = limit(self.last + step * eighths(code) / 8);
        self.step = ((step * GROWTH[usize::from(code & 7)]) >> 8).clamp(127, 24576);
        self.last
    }

    pub fn creative(&mut self, code: u8) -> i32 {
        const GROWTH: [i32; 8] = [230, 230, 230, 230, 307, 409, 512, 614];
        let step = self.step.max(511);
        let change = (step * eighths(code).abs()) >> 3;
        // The sound goes slowly back to silence
        let last = (self.last * 254) >> 8;
        self.last = limit(if code & 8 == 0 { last + change } else { last - change });
        self.step = ((step * GROWTH[usize::from(code & 7)]) >> 8).clamp(511, 32767);
        self.last
    }

    pub fn oki(&mut self, code: u8) -> i32 {
        // Its table is a part of the one of the IMA
        const FIRST: usize = 8;
        let step = STEPS[FIRST + self.step as usize];
        let parts = (0..3).filter(|i| code >> i & 1 == 1).map(|i| step >> (2 - i));
        let change = (step >> 3) + parts.sum::<i32>();
        let last = if code & 8 == 0 { self.last + change } else { self.last - change };
        self.last = last.clamp(-0x800, 0x7ff);
        let growth = [-1, -1, -1, -1, 2, 4, 6, 8][usize::from(code & 7)];
        self.step = (self.step + growth).clamp(0, 48);
        self.last * 16
    }

    /// The IMA codes as Duck has them, with only one rounding.
    pub fn duck(&mut self, code: u8) -> i32 {
        let change = (STEPS[self.step as usize] * eighths(code).abs()) >> 3;
        self.last = limit(if code & 8 == 0 { self.last + change } else { self.last - change });
        let growth = [-1, -1, -1, -1, 2, 4, 6, 8][usize::from(code & 7)];
        self.step = (self.step + growth).clamp(0, 88);
        self.last
    }

    /// The codes of the Sound Blaster, with 2 to 4 bits, and how many bits they are shifted.
    pub fn sound_blaster(&mut self, code: u8, bits: u32, shift: i32) -> i32 {
        let size = i32::from(code) & ((1 << (bits - 1)) - 1);
        let change = size << (7 + self.step + shift);
        let is_negative = code >> (bits - 1) & 1 == 1;
        let last = if is_negative { self.last - change } else { self.last + change };
        self.last = last.clamp(-0x4000, 0x3f80);
        if size >= 2 * bits as i32 - 3 && self.step < 3 {
            self.step += 1;
        } else if size == 0 && self.step > 0 {
            self.step -= 1;
        }
        self.last * 2
    }

    /// A byte as in files of the 3DO, whose square or cube is the change.
    pub fn power(&mut self, code: u8, is_cube: bool) -> i32 {
        let code = i32::from(code as i8);
        let change = if is_cube { code * code * code / 64 } else { 2 * code * code.abs() };
        // Each second code starts anew
        self.last = limit(if code & 1 == 1 { self.last + change } else { change });
        self.last
    }

    /// 28 samples in 16 bytes.
    pub fn playstation(&mut self, block: &[u8], output: &mut Vec<i32>) -> Result<()> {
        const FACTORS: [[i32; 2]; 5] = [[0, 0], [60, 0], [115, -52], [98, -55], [122, -60]];
        let [a, b] = *FACTORS.get(usize::from(block[0] >> 4)).ok_or(DAMAGED)?;
        let shift = block[0] & 15;
        let is_end = block[1] >= 7;
        for code in block[2..16].iter().flat_map(|byte| [byte & 15, byte >> 4]) {
            let change = i32::from((i16::from(code) << 12) >> shift);
            let sample = limit(change + (self.last * a + self.before * b) / 64);
            (self.before, self.last) = (self.last, if is_end { 0 } else { sample });
            output.push(self.last);
        }
        Ok(())
    }

    /// 14 samples in 8 bytes, or fewer in the last ones.
    pub fn gamecube(&mut self, block: &[u8], factors: &[[i16; 2]; 8], output: &mut Vec<i32>) {
        let [a, b] = factors[usize::from(block[0] >> 4 & 7)].map(i32::from);
        let scale = 1 << (block[0] & 15);
        for code in block[1..].iter().flat_map(|byte| [byte >> 4, byte & 15]) {
            let change = i32::from((code << 4) as i8 >> 4) * scale;
            let guess = self.last.wrapping_mul(a).wrapping_add(self.before.wrapping_mul(b));
            let sample = (change << 11).wrapping_add(1024).wrapping_add(guess) >> 11;
            (self.before, self.last) = (self.last, limit(sample));
            output.push(self.last);
        }
    }
}

/// How many samples Duck DK3 has for each channel in this many bytes.
pub(super) fn dk3_length(size: usize) -> usize {
    size.saturating_sub(16) * 2 / 3 * 2
}

/// Decodes DK3, where a code for the difference of both channels is for two samples.
pub(super) fn decode_dk3(packet: &[u8]) -> Result<Vec<Vec<i32>>> {
    let head = packet.get(..16).ok_or(CUT_OFF)?;
    let number = |at: usize| i32::from(i16::from_le_bytes([head[at], head[at + 1]]));
    if head[14].max(head[15]) > 88 {
        return Err(DAMAGED);
    }
    let mut sum = State { last: number(10), before: 0, step: head[14].into() };
    let mut difference = State { last: number(12), before: 0, step: head[15].into() };
    let mut channels = vec![Vec::new(), Vec::new()];
    let length = dk3_length(packet.len());
    let mut codes = packet[16..].iter().flat_map(|byte| [byte & 15, byte >> 4]);
    while let (Some(a), Some(b), Some(c)) = (codes.next(), codes.next(), codes.next()) {
        sum.duck(a);
        difference.duck(b);
        for i in 0..2 {
            if i == 1 {
                sum.duck(c);
            }
            channels[0].push(limit(sum.last + difference.last));
            channels[1].push(limit(sum.last - difference.last));
        }
    }
    channels.iter_mut().for_each(|channel| channel.truncate(length));
    Ok(channels)
}

/// Decodes a packet of a Flash video.
pub(super) fn decode_flash(packet: &[u8], count: usize) -> Result<Vec<Vec<i32>>> {
    const GROWTH: [&[i32]; 4] = [
        &[-1, 2],
        &[-1, -1, 2, 4],
        &[-1, -1, -1, -1, 2, 4, 6, 8],
        &[-1, -1, -1, -1, -1, -1, -1, -1, 1, 2, 4, 6, 8, 10, 13, 16],
    ];
    let mut bits = BitReader::new(packet);
    let size = bits.bits(2)? + 2;
    let mut channels = vec![Vec::new(); count];
    let mut states = vec![State::default(); count];
    // Parts with up to 4096 samples start with a whole one
    while bits.remaining() >= 22 * count {
        for (state, channel) in states.iter_mut().zip(&mut channels) {
            state.last = bits.signed(16)?;
            state.step = bits.bits(6)? as i32;
            channel.push(state.last);
        }
        for _ in 1..4096 {
            if bits.remaining() < size as usize * count {
                break;
            }
            for (state, channel) in states.iter_mut().zip(&mut channels) {
                let code = bits.bits(size)?;
                let step = STEPS[state.step as usize];
                let parts = (0..size - 1).filter(|i| code >> i & 1 == 1);
                let change =
                    (step >> (size - 1)) + parts.map(|i| step >> (size - 2 - i)).sum::<i32>();
                let is_negative = code >> (size - 1) == 1;
                state.last = limit(state.last + if is_negative { -change } else { change });
                let growth = GROWTH[size as usize - 2][code as usize & ((1 << (size - 1)) - 1)];
                state.step = (state.step + growth).clamp(0, 88);
                channel.push(state.last);
            }
        }
    }
    Ok(channels)
}
