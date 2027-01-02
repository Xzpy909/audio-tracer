//! HCOM, the compressed sound of old Macintosh computers: 8 bits in one channel, packed with a Huffman
//! code.
//!
//! ```no_run
//! let file = std::fs::read("whiplash.hcom")?;
//! let hcom = audio_tracer::hcom::HcomFile::new(&file)?;
//! for frame in hcom.frames() {
//!     println!("{} samples", frame?.len());
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use crate::chunks::Order;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// The samples of a frame.
const FRAME: usize = 4096;

const CUT_OFF: DecodeError = DecodeError::Invalid("the start of an HCOM file is cut off");

/// An HCOM file in memory, with the 128 bytes before the sound in which computers without the files of a
/// Macintosh store what belongs to it (MacBinary).
#[derive(Clone, Debug)]
pub struct HcomFile<'a> {
    sample_rate: u32,
    /// Whether the codes are for changes and not for samples.
    has_changes: bool,
    /// The tree of the codes. A branch has the places of the next two. A leaf has a negative number and its
    /// value.
    tree: Vec<[i16; 2]>,
    first: u8,
    /// How many samples there are.
    length: usize,
    data: &'a [u8],
}

impl<'a> HcomFile<'a> {
    /// Reads the start of a file. If the file is cut off, it has the sound up to there.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        if !is_hcom(file) {
            return Err(DecodeError::Invalid("this is not an HCOM file"));
        }
        let field = |start, size| Order::Big.field(file, start, size).ok_or(CUT_OFF);
        let length = field(132, 4)? as usize;
        let has_changes = match field(140, 4)? {
            0 => false,
            1 => true,
            _ => return Err(DecodeError::Unsupported("this kind of HCOM")),
        };
        let part = field(144, 4)? as u32;
        if !(1..=4).contains(&part) {
            return Err(DecodeError::Invalid("the sample rate of an HCOM file is not possible"));
        }
        let size = field(148, 2)? as usize;
        let tree = file.get(150..150 + 4 * size).ok_or(CUT_OFF)?;
        let number = |bytes: &[u8]| i16::from_be_bytes([bytes[0], bytes[1]]);
        let tree: Vec<_> = tree.chunks_exact(4).map(|e| [number(e), number(&e[2..])]).collect();
        let is_wrong = |&place: &i16| usize::try_from(place).map_or(true, |place| place >= size);
        if size == 0 || tree.iter().any(|entry| entry[0] >= 0 && entry.iter().any(is_wrong)) {
            return Err(DecodeError::Invalid("an HCOM file has a wrong code"));
        }
        // There is a byte without a meaning after the tree.
        let rest = file.get(151 + 4 * size..).unwrap_or(&[]);
        let (&first, data) = rest.split_first().ok_or(CUT_OFF)?;
        Ok(HcomFile { sample_rate: 22050 / part, has_changes, tree, first, length, data })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Always one speaker.
    pub fn speakers(&self) -> &[Speaker] {
        &[Speaker::FrontCenter]
    }

    /// Decodes the file from the start.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + '_ {
        let mut bits = self.data.iter().flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1));
        let mut last = self.first;
        let mut left = self.length;
        std::iter::from_fn(move || {
            let mut samples = Vec::with_capacity(FRAME.min(left));
            if left == self.length && left > 0 {
                samples.push(i32::from(last) - 128);
            }
            'samples: while samples.len() < FRAME.min(left) {
                let mut entry = self.tree[0];
                while entry[0] >= 0 {
                    let Some(bit) = bits.next() else { break 'samples };
                    entry = self.tree[entry[usize::from(bit)] as usize];
                }
                let value = entry[1] as u8;
                last = if self.has_changes { last.wrapping_add(value) } else { value };
                samples.push(i32::from(last) - 128);
            }
            left = if samples.len() < FRAME { 0 } else { left - samples.len() };
            (!samples.is_empty())
                .then(|| Ok(Frame::from_whole(self.sample_rate, self.speakers(), &[samples], 8)))
        })
    }
}

/// Whether a file starts like one with HCOM.
fn is_hcom(file: &[u8]) -> bool {
    file.get(65..69) == Some(b"FSSD") && file.get(128..132) == Some(b"HCOM")
}
