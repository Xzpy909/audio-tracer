//! The start of each packet, which says what it has and where ("table of contents").

use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

const OBJECTS: DecodeError = DecodeError::Unsupported("AC-4 with objects");

/// The channels of a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Their number in the standard (`ch_mode`), from 0 to 14.
    pub mode: u8,
    /// Some channels can be empty: those at the back, the one in the center, and all above (0), or those that
    /// are above at the back (1) or in front (2).
    pub has_back: bool,
    pub has_center: bool,
    pub tops: u8,
}

/// A part of a packet with sound ("substream").
#[derive(Clone, Debug)]
pub struct Part {
    pub layout: Layout,
    /// The channels that are added to five are made from the surround channels instead of the ones in front.
    pub from_surround: bool,
    /// For each of the parts that follow each other in time: it needs no packet before.
    pub starts: Vec<bool>,
    /// Which data of the packet this is. The ones for later follow. There is none if the packet only
    /// mentions the part.
    pub index: Option<usize>,
}

/// What can be chosen, such as a language.
#[derive(Clone, Debug)]
pub struct Presentation {
    /// Which groups of parts it has. Their sound is added.
    pub groups: Vec<usize>,
    /// The sound of a packet is in so many parts after each other.
    pub factor: usize,
    /// The sound is only complete with so many packets.
    pub fraction: usize,
    /// It is made for headphones, and its parts have two channels whatever they say.
    pub is_for_ears: bool,
}

#[derive(Clone, Debug)]
pub struct Toc {
    pub sequence: u32,
    /// The sound has 48000 and not 44100 samples per second.
    pub is_48: bool,
    /// The number of the frame rate.
    pub rate: usize,
    pub presentations: Vec<Presentation>,
    pub groups: Vec<Vec<Part>>,
    /// The bytes before the first data, and those of each.
    pub start: usize,
    pub sizes: Vec<usize>,
}

/// A number that goes on in steps of `count` bits.
pub fn long_number(bits: &mut BitReader, count: u32) -> Result<usize> {
    let mut value = 0;
    loop {
        value += bits.size(count)?;
        if !bits.flag()? {
            return Ok(value);
        }
        if value >= 1 << 32 {
            return Err(DecodeError::Invalid("an AC-4 packet has a number that is too large"));
        }
        value = (value + 1) << count;
    }
}

/// A number of `count` bits. If it has only ones, more is added.
fn number(bits: &mut BitReader, count: u32, more: u32) -> Result<usize> {
    let value = bits.size(count)?;
    Ok(value + if value == (1 << count) - 1 { long_number(bits, more)? } else { 0 })
}

/// How many there are, in two bits, where 0 means at least 4.
fn count(bits: &mut BitReader) -> Result<usize> {
    Ok(match bits.size(2)? {
        0 => long_number(bits, 2)? + 4,
        count => count,
    })
}

/// Skips data about other data.
fn skip_emdf(bits: &mut BitReader) -> Result<()> {
    number(bits, 2, 2)?;
    number(bits, 3, 3)?;
    if bits.flag()? {
        number(bits, 2, 2)?;
    }
    // Two fields for protection
    let sizes = [bits.bits(2)?, bits.bits(2)?];
    for size in sizes {
        bits.skip([0, 8, 32, 128][size as usize])?;
    }
    Ok(())
}

fn skip_content_type(bits: &mut BitReader) -> Result<()> {
    bits.skip(3)?;
    if bits.flag()? {
        let size = if bits.flag()? { 17 } else { 8 * bits.size(6)? };
        bits.skip(size)?;
    }
    Ok(())
}

impl Toc {
    /// Reads the start of a packet. The bits are at its first byte.
    pub fn read(bits: &mut BitReader) -> Result<Self> {
        let start = bits.position();
        let version = number(bits, 2, 2)?;
        if version > 2 {
            return Err(DecodeError::Unsupported("this version of AC-4"));
        }
        let sequence = bits.bits(10)?;
        if bits.flag()? && bits.bits(3)? > 0 {
            bits.skip(2)?;
        }
        let is_48 = bits.flag()?;
        let rate = bits.size(4)?;
        if rate > 13 || !is_48 && rate != 13 {
            return Err(DecodeError::Invalid("an AC-4 packet has a frame rate that is reserved"));
        }
        bits.skip(1)?;
        let count = match bits.flag()? {
            true => 1,
            false if bits.flag()? => long_number(bits, 2)? + 2,
            false => 0,
        };
        let mut base = 0;
        if bits.flag()? {
            base = bits.size(5)? + 1;
            if base == 32 {
                base += long_number(bits, 3)?;
            }
        }
        let mut toc = Toc {
            sequence,
            is_48,
            rate,
            presentations: Vec::new(),
            groups: Vec::new(),
            start: 0,
            sizes: Vec::new(),
        };
        if version < 2 {
            for _ in 0..count {
                toc.read_presentation(version, bits)?;
            }
        } else {
            if bits.flag()? {
                bits.skip(16)?;
                if bits.flag()? {
                    bits.skip(128)?;
                }
            }
            for _ in 0..count {
                toc.read_new_presentation(version, bits)?;
            }
            let all = toc.presentations.iter();
            let groups = all.clone().flat_map(|one| &one.groups).max().map_or(0, |&last| last + 1);
            // How often a part comes is the same for all that share a group.
            for group in 0..groups {
                let users = toc.presentations.iter().filter(|one| one.groups.contains(&group));
                let factor = users.map(|one| one.factor).max().unwrap_or(1);
                let parts = toc.read_group(version, factor, bits)?;
                toc.groups.push(parts);
            }
        }
        for one in toc.presentations.iter().filter(|one| one.is_for_ears) {
            for &group in &one.groups {
                let parts = toc.groups.get_mut(group).into_iter().flatten();
                // These two numbers mean two channels here: for any sound, and for speech.
                parts
                    .filter(|part| matches!(part.layout.mode, 5 | 6))
                    .for_each(|part| part.layout.mode = 1);
            }
        }
        let sizes = self::count(bits)?;
        if sizes > 1 || bits.flag()? {
            for _ in 0..sizes {
                let more = bits.flag()?;
                let size = bits.size(10)?;
                toc.sizes.push(size + if more { long_number(bits, 2)? << 10 } else { 0 });
            }
        } else {
            // The rest of the packet
            toc.sizes.push(usize::MAX);
        }
        toc.start = (bits.position() - start).div_ceil(8) + base;
        Ok(toc)
    }

    pub fn sample_rate(&self) -> u32 {
        if self.is_48 {
            48000
        } else {
            44100
        }
    }

    /// The first presentation that has sound, and its parts.
    pub fn choose(&self) -> Option<(&Presentation, Vec<Part>)> {
        let parts = |one: &Presentation| {
            let groups = one.groups.iter().filter_map(|&group| self.groups.get(group));
            groups.flatten().filter(|part| part.index.is_some()).cloned().collect::<Vec<_>>()
        };
        let mut all = self.presentations.iter().map(|one| (one, parts(one)));
        all.find(|(_, parts)| !parts.is_empty())
    }

    /// How many parts follow each other in the time of a packet.
    fn factor(&self, bits: &mut BitReader) -> Result<usize> {
        Ok(match self.rate {
            2..=4 if bits.flag()? => 2 << bits.bits(1)?,
            0 | 1 | 7..=9 if bits.flag()? => 2,
            _ => 1,
        })
    }

    /// A presentation of the first version.
    fn read_presentation(&mut self, version: usize, bits: &mut BitReader) -> Result<()> {
        let is_single = bits.flag()?;
        let config = if is_single { 5 } else { number(bits, 3, 2)? };
        let mut kind = 0;
        while bits.flag()? {
            kind += 1;
        }
        let mut has_more = true;
        if is_single || config != 6 {
            bits.skip(3)?;
            if bits.flag()? {
                long_number(bits, 2)?;
            }
            let factor = self.factor(bits)?;
            skip_emdf(bits)?;
            let mut parts = Vec::new();
            let has_high = !is_single && bits.flag()?;
            if config <= 5 {
                for i in 0..[2, 2, 2, 3, 3, 1][config] {
                    parts.push(self.read_part(false, factor, bits)?);
                    if i == 0 && has_high {
                        number(bits, 2, 2)?;
                    }
                }
            } else {
                self.skip_extension(version, config, bits)?;
            }
            bits.skip(1)?;
            has_more = bits.flag()?;
            // Parts for a louder dialogue are not for listening. Others are mixed.
            if matches!(config, 1 | 4) {
                parts.remove(1);
            }
            if !parts.is_empty() && kind == 0 {
                let groups = vec![self.groups.len()];
                self.groups.push(parts);
                self.presentations.push(Presentation {
                    groups,
                    factor,
                    fraction: 1,
                    is_for_ears: false,
                });
            }
        }
        if has_more {
            for _ in 0..count(bits)? {
                skip_emdf(bits)?;
            }
        }
        Ok(())
    }

    fn skip_extension(
        &mut self,
        version: usize,
        config: usize,
        bits: &mut BitReader,
    ) -> Result<()> {
        let mut size = bits.size(5)?;
        if bits.flag()? {
            size += long_number(bits, 2)? << 5;
        }
        let end = bits.position() + 8 * size;
        if version == 1 && config == 7 {
            self.read_new_presentation(version, bits)?;
        }
        let rest = end.checked_sub(bits.position());
        bits.skip(rest.ok_or(DecodeError::Invalid("an AC-4 packet has a wrong size"))?)
    }

    fn read_new_presentation(&mut self, version: usize, bits: &mut BitReader) -> Result<()> {
        let is_single = bits.flag()?;
        let config = if is_single { usize::MAX } else { number(bits, 3, 2)? };
        let mut kind = 0;
        if version != 1 {
            while bits.flag()? {
                kind += 1;
            }
        }
        let mut has_more = true;
        if config != 6 {
            if version != 1 {
                bits.skip(3)?;
            }
            if bits.flag()? {
                long_number(bits, 2)?;
            }
            let factor = self.factor(bits)?;
            let fraction = match self.rate {
                5..=9 if factor == 1 => 1 << bits.bits(1)?,
                10..=12 if bits.flag()? => 2 << bits.bits(1)?,
                _ => 1,
            };
            skip_emdf(bits)?;
            if bits.flag()? {
                bits.skip(1)?;
            }
            if !is_single {
                bits.skip(1)?;
            }
            let count = match config {
                usize::MAX => 1,
                0..=2 => 2,
                3 | 4 => 3,
                5 => number(bits, 2, 2)? + 2,
                _ => 0,
            };
            let mut groups = Vec::new();
            for _ in 0..count {
                if version == 1 {
                    let parts = self.read_group(version, factor, bits)?;
                    groups.push(self.groups.len());
                    self.groups.push(parts);
                } else {
                    groups.push(number(bits, 3, 2)?);
                }
            }
            if count == 0 {
                self.skip_extension(version, config, bits)?;
            }
            bits.skip(1)?;
            has_more = bits.flag()?;
            // The data about the whole presentation
            bits.skip(2)?;
            number(bits, 2, 2)?;
            if matches!(config, 1 | 4) {
                // The groups are read for all presentations, also if this one does not use them.
                groups.swap_remove(1);
            }
            if count > 0 {
                self.presentations.push(Presentation {
                    groups,
                    factor,
                    fraction,
                    is_for_ears: kind == 2,
                });
            }
        }
        if has_more {
            for _ in 0..count(bits)? {
                skip_emdf(bits)?;
            }
        }
        Ok(())
    }

    fn read_group(
        &mut self,
        version: usize,
        factor: usize,
        bits: &mut BitReader,
    ) -> Result<Vec<Part>> {
        let has_data = bits.flag()?;
        let has_high = bits.flag()?;
        let count = if bits.flag()? { 1 } else { number(bits, 2, 2)? + 2 };
        if !bits.flag()? {
            return Err(OBJECTS);
        }
        let mut parts = Vec::new();
        for _ in 0..count {
            if version == 1 {
                bits.skip(1)?;
            }
            let mut part = self.read_part(true, factor, bits)?;
            part.index = match has_data {
                true => Some(number(bits, 2, 2)?),
                false => None,
            };
            if has_high && has_data {
                number(bits, 2, 2)?;
            }
            parts.push(part);
        }
        if bits.flag()? {
            skip_content_type(bits)?;
        }
        Ok(parts)
    }

    /// What is known about a part. In the newer kind, the index follows.
    fn read_part(&mut self, is_new: bool, factor: usize, bits: &mut BitReader) -> Result<Part> {
        let ones = bits.ahead().leading_ones();
        let mode = match ones {
            0..=1 => {
                bits.skip(ones as usize + 1)?;
                ones as u8
            }
            2..=3 => match bits.bits(4)? {
                15 => return Err(DecodeError::Invalid("an AC-4 packet has wrong channels")),
                code => code as u8 - 10,
            },
            4..=6 => match bits.bits(7)? as u8 - 120 {
                code @ 0..=5 => code + 5,
                // Only the newer kind has more channels.
                _ if !is_new => 16,
                _ => match bits.bits(1)? as u8 {
                    code if ones == 6 => 11 + code,
                    _ => 16,
                },
            },
            _ if !is_new => {
                bits.skip(7)?;
                long_number(bits, 2)?;
                16
            }
            _ => match bits.bits(9)? as u8 {
                code @ 252..=254 => code - 252 + 13,
                255 => {
                    long_number(bits, 2)?;
                    16
                }
                _ => 16,
            },
        };
        if mode == 16 {
            return Err(DecodeError::Unsupported("these channels of AC-4"));
        }
        let mut layout = Layout { mode, has_back: true, has_center: true, tops: 3 };
        if matches!(mode, 11..=14) {
            (layout.has_back, layout.has_center) = (bits.flag()?, bits.flag()?);
            layout.tops = bits.bits(2)? as u8;
        }
        if self.is_48 && bits.flag()? {
            bits.skip(1)?;
        }
        if bits.flag()? && bits.bits(3)? & 1 == 1 {
            bits.skip(2)?;
        }
        let from_surround = matches!(mode, 7..=10) && bits.flag()?;
        if !is_new && bits.flag()? {
            skip_content_type(bits)?;
        }
        let starts = (0..factor).map(|_| bits.flag()).collect::<Result<_>>()?;
        let index = if is_new { None } else { Some(number(bits, 2, 2)?) };
        Ok(Part { layout, from_surround, starts, index })
    }
}
