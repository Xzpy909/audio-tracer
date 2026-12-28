//! The start of a file.

use crate::error::{DecodeError, Result};
use crate::tags::skip_id3;

/// Leaves out what comes before the start.
pub(super) fn skip_tags(file: &[u8]) -> &[u8] {
    let file = skip_id3(file);
    let zeros = file.iter().take_while(|&&byte| byte == 0).count();
    &file[zeros..]
}

/// The settings of a file, and where its packets are.
#[derive(Clone, Debug)]
pub(super) struct Header {
    /// 3990 stands for version 3.99.
    pub version: u16,
    /// How strong the compression is, from 1 to 5.
    pub level: u16,
    pub channels: usize,
    pub depth: u32,
    pub sample_rate: u32,
    /// The samples in a packet, and in the last one.
    pub packet_length: u32,
    pub last_length: u32,
    /// Old files can have a simple sum instead of a CRC.
    pub has_crc: bool,
    /// Where each packet starts, in bits.
    pub starts: Vec<usize>,
}

/// Reads numbers with the lowest byte first.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let error = DecodeError::Invalid("the start of a file of Monkey's Audio is cut off");
        let taken;
        (taken, self.0) = self.0.split_at_checked(count).ok_or(error)?;
        Ok(taken)
    }

    fn short(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn long(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

const FLAG_8_BITS: u16 = 1;
const FLAG_CRC: u16 = 1 << 1;
const FLAG_PEAK: u16 = 1 << 2;
const FLAG_24_BITS: u16 = 1 << 3;
const FLAG_TABLE_LENGTH: u16 = 1 << 4;
const FLAG_NO_WAV_START: u16 = 1 << 5;
const FLAG_FLOAT: u16 = 1 << 12;

impl Header {
    pub fn read(file: &[u8]) -> Result<Self> {
        let mut bytes = Bytes(file);
        match bytes.take(4) {
            Ok(b"MAC ") => {}
            Ok(b"MACF") => {
                return Err(DecodeError::Unsupported("floating point in Monkey's Audio"))
            }
            _ => return Err(DecodeError::Invalid("this is not Monkey's Audio")),
        }
        let version = bytes.short()?;
        let header = match version {
            ..3800 => Err(DecodeError::Unsupported("Monkey's Audio before version 3.80")),
            3980.. => Self::read_new(version, bytes, file),
            _ => Self::read_old(version, bytes),
        }?;

        if !(1..=32).contains(&header.channels) || header.sample_rate == 0 {
            return Err(DecodeError::Invalid("the settings of Monkey's Audio are not possible"));
        }
        let most = if header.level == 5 { 10_000_000 } else { 1_000_000 };
        if header.packet_length > most || header.last_length > header.packet_length {
            return Err(DecodeError::Invalid("a packet of Monkey's Audio can not be this long"));
        }
        let level = header.level;
        if !(1..=5).contains(&level)
            || level == 5 && version < 3950
            || !matches!(header.depth, 8 | 16 | 24 | 32)
            || header.depth == 32 && version < 3990
            || header.channels > 2 && version < 3950
        {
            return Err(DecodeError::Unsupported("these settings of Monkey's Audio"));
        }
        Ok(header)
    }

    fn read_new(version: u16, mut bytes: Bytes, file: &[u8]) -> Result<Self> {
        bytes.short()?;
        let size = bytes.long()? as usize;
        let settings_size = bytes.long()? as usize;
        let table_size = bytes.long()? as usize;

        let mut bytes = Bytes(file);
        bytes.take(size)?;
        let mut settings = Bytes(bytes.take(settings_size)?);
        let level = settings.short()?;
        let flags = settings.short()?;
        let packet_length = settings.long()?;
        let last_length = settings.long()?;
        let count = settings.long()? as usize;
        let depth = settings.short()?.into();
        let channels = settings.short()?.into();
        let sample_rate = settings.long()?;
        if flags & FLAG_FLOAT != 0 {
            return Err(DecodeError::Unsupported("floating point in Monkey's Audio"));
        }
        let mut table = Bytes(bytes.take(table_size)?);
        Ok(Header {
            version,
            level: read_level(level),
            channels,
            depth,
            sample_rate,
            packet_length,
            last_length,
            has_crc: true,
            starts: read_starts(&mut table, count)?,
        })
    }

    fn read_old(version: u16, mut bytes: Bytes) -> Result<Self> {
        let level = read_level(bytes.short()?);
        let flags = bytes.short()?;
        let channels = bytes.short()?.into();
        let sample_rate = bytes.long()?;
        let wav_start = bytes.long()? as usize;
        bytes.long()?;
        let count = bytes.long()? as usize;
        let last_length = bytes.long()?;
        if flags & FLAG_PEAK != 0 {
            bytes.long()?;
        }
        let table_length =
            if flags & FLAG_TABLE_LENGTH != 0 { bytes.long()? as usize } else { count };
        if flags & FLAG_NO_WAV_START == 0 {
            bytes.take(wav_start)?;
        }
        let mut table = Bytes(bytes.take(table_length.saturating_mul(4))?);
        let mut starts = read_starts(&mut table, count)?;
        if version == 3800 {
            // Packets can start within a byte.
            for (start, &bits) in starts.iter_mut().zip(bytes.take(table_length)?) {
                *start += usize::from(bits);
            }
        }
        Ok(Header {
            version,
            level,
            channels,
            depth: match flags {
                _ if flags & FLAG_8_BITS != 0 => 8,
                _ if flags & FLAG_24_BITS != 0 => 24,
                _ => 16,
            },
            sample_rate,
            packet_length: match version {
                3950.. => 4 * 73728,
                3900.. => 73728,
                _ if level == 4 => 73728,
                _ => 9216,
            },
            last_length,
            has_crc: flags & FLAG_CRC != 0 || version >= 3930,
            starts,
        })
    }

    /// Where the numbers of 4 bytes start for a packet, in bytes.
    pub fn base(&self, start: usize) -> usize {
        let start = start / 8;
        start - start.wrapping_sub(self.starts[0] / 8) % 4
    }

    /// If a packet can be marked as silent, or as the same sound for both speakers.
    pub fn has_special_packets(&self) -> bool {
        self.version > 3820
    }

    /// The channels that are stored as their mean and their difference to the next one.
    pub fn pairs(&self) -> &'static [usize] {
        match self.channels {
            2 => &[0],
            _ if self.depth == 8 || self.depth == 32 => &[],
            4 => &[0, 2],
            6 => &[0, 4],
            8.. => &[0, 4, 6],
            _ => &[],
        }
    }
}

fn read_level(level: u16) -> u16 {
    if level.is_multiple_of(1000) {
        level / 1000
    } else {
        0
    }
}

/// Reads where the packets start, in bits.
fn read_starts(table: &mut Bytes, count: usize) -> Result<Vec<usize>> {
    if count > table.0.len() / 4 {
        return Err(DecodeError::Invalid("the list of packets of Monkey's Audio is too short"));
    }
    // After 4 GB, the numbers start again at 0.
    let (mut high, mut last) = (0u64, 0);
    (0..count)
        .map(|_| {
            let start = table.long()?;
            if start < last {
                high += 1 << 32;
            }
            last = start;
            let start = (high + u64::from(start)).checked_mul(8);
            let start = start.and_then(|start| usize::try_from(start).ok());
            start.ok_or(DecodeError::Invalid("a packet of Monkey's Audio has no possible place"))
        })
        .collect()
}
