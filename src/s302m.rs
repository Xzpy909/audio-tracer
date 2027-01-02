//! SMPTE 302M, the samples without compression in the transport streams of television studios.
//!
//! A demuxer gives the packets, which are the PES packets of a stream with the name `BSSD`.
//!
//! ```
//! // Two channels with 16 bits, and one sample in each
//! let packet = [0, 5, 0, 0, 0x00, 0x02, 0x00, 0x00, 0x70];
//! let frame = audio_tracer::s302m::decode(&packet)?;
//! assert_eq!(frame.sample_rate(), 48000);
//! assert_eq!(frame.channels(), [[0.5], [-0.25]]);
//! # Ok::<(), audio_tracer::DecodeError>(())
//! ```

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// The words that a compressed format starts with in place of samples (SMPTE 337M), if it uses 16,
/// 20 or 24 bits.
const SYNC: [[u32; 2]; 3] = [[0xf872, 0x4e1f], [0x6f872, 0x54e1f], [0x96f872, 0xa54e1f]];

/// Decodes a packet, which has 2, 4, 6 or 8 channels with 16, 20 or 24 bits and 48 kHz.
///
/// The packet does not say which speakers the channels are for, so these are the usual ones for
/// their number. In place of samples, studios also send Dolby E, AC-3 and others this way. If the
/// packet has the start of such data, this is an error.
pub fn decode(packet: &[u8]) -> Result<Frame> {
    const CUT_OFF: DecodeError = DecodeError::Invalid("an SMPTE 302M packet is cut off");
    let (head, rest) = packet.split_at_checked(4).ok_or(CUT_OFF)?;
    let size = usize::from(u16::from_be_bytes([head[0], head[1]]));
    let count = 2 * usize::from(head[2] >> 6) + 2;
    let bits = match head[3] >> 4 & 3 {
        3 => {
            return Err(DecodeError::Invalid(
                "an SMPTE 302M packet has no possible size of samples",
            ))
        }
        size => 16 + 4 * u32::from(size),
    };
    let data = rest.get(..size).ok_or(CUT_OFF)?;
    // Each sample has four more bits, which are not needed here.
    let length = 8 * size / ((bits as usize + 4) * count);
    let mut reader = BitReader::new(data);
    let mut channels = vec![Vec::with_capacity(length); count];
    for _ in 0..length {
        for channel in &mut channels {
            // The lowest bit comes first
            let sample = reader.bits(bits)?.reverse_bits() as i32;
            channel.push(sample >> (32 - bits));
            reader.skip(4)?;
        }
    }
    for pair in channels.chunks_exact(2) {
        let word = |sample: i32, size| (sample << (32 - bits)) as u32 >> (32 - size);
        let is_sync = |(&a, &b): (&i32, &i32)| {
            (16..).step_by(4).zip(SYNC).any(|(size, sync)| [word(a, size), word(b, size)] == sync)
        };
        if pair[0].iter().zip(&pair[1]).any(is_sync) {
            return Err(DecodeError::Unsupported("compressed data in an SMPTE 302M packet"));
        }
    }
    Ok(Frame::from_whole(48000, &Speaker::usual(count), &channels, bits))
}
