//! PAF videos of Amazing Studio. 2205 samples of two channels have 4922 bytes: 256 numbers, and then for
//! each sample which of them it is.

use super::plain::wide;
use super::{number, split, Decoder as AnyDecoder, Sound, CUT_OFF, NO_FORMAT, NO_SOUND};
use crate::error::Result;

const SAMPLES: usize = 2205;
const NUMBERS: usize = 512;
const FRAME: usize = NUMBERS + 2 * SAMPLES;

/// The file has a list of blocks. Those with sound fill a buffer again and again. The decoder gets each
/// one, and an empty packet where the buffer starts again.
pub(super) fn read(file: &[u8]) -> Result<Sound<'_>> {
    let head = file.get(132..).ok_or(CUT_OFF)?;
    let (frames, block) = (number(head, 0, 4)?, number(head, 20, 4)?);
    let (blocks, start) = (number(head, 28, 4)?, number(head, 32, 4)?);
    // The lists are as long as some whole blocks with 2048 bytes.
    let list = |count: usize| count.checked_mul(4)?.checked_next_multiple_of(2048);
    let list = list(frames).and_then(|size| size.checked_mul(2)?.checked_add(2048));
    let list = list.and_then(|start| file.get(start..)).ok_or(CUT_OFF)?;
    if block == 0 {
        return Err(NO_FORMAT);
    }
    let mut packets: Vec<&[u8]> = Vec::new();
    let data = file.get(start..).ok_or(CUT_OFF)?.chunks(block);
    for (place, data) in list.chunks_exact(4).take(blocks).zip(data) {
        let place = number(place, 0, 4)?;
        if place >> 31 == 1 {
            if place == 1 << 31 {
                packets.push(&[]);
            }
            packets.push(data);
        }
    }
    if packets.is_empty() {
        return Err(NO_SOUND);
    }
    Ok(Sound::new(22050, 2, packets, AnyDecoder::Paf(Decoder { rest: Vec::new() })))
}

#[derive(Clone, Debug)]
pub(super) struct Decoder {
    /// The start of a frame that goes on in the next packet.
    rest: Vec<u8>,
}

impl Decoder {
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<Vec<i32>>> {
        if packet.is_empty() {
            self.rest.clear();
        }
        self.rest.extend(packet);
        let mut samples = Vec::new();
        let frames = self.rest.chunks_exact(FRAME);
        let rest = frames.remainder().to_vec();
        for frame in frames {
            let (numbers, codes) = frame.split_at(NUMBERS);
            let numbers: Vec<i32> = wide(numbers).collect();
            samples.extend(codes.iter().map(|&code| numbers[usize::from(code)]));
        }
        self.rest = rest;
        Ok(split(samples, 2))
    }
}
