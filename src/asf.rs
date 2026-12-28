//! Takes the packets of a sound out of ASF files, which are the ones with the ending `.wma`.

use crate::chunks::{Layout, Order};
use crate::error::{DecodeError, Result};

type Name = [u8; 16];

const HEADER: Name = *b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c";
const DATA: Name = *b"\x36\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c";
const FILE: Name = *b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\x00\xc0\x0c\x20\x53\x65";
const STREAM: Name = *b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65";
const EXTENSION: Name = *b"\xb5\x03\xbf\x5f\x2e\xa9\xcf\x11\x8e\xe3\x00\xc0\x0c\x20\x53\x65";
const MORE_STREAM: Name = *b"\xcb\xa5\xe6\x14\x72\xc6\x32\x43\x83\x99\xa9\x69\x52\x06\x5b\x5a";
const PROTECTION: Name = *b"\xfb\xb3\x11\x22\x23\xbd\xd2\x11\xb4\xb7\x00\xa0\xc9\x55\xfc\x6e";
const MORE_PROTECTION: Name = *b"\x14\xe6\x8a\x29\x22\x26\x17\x4c\xb9\x35\xda\xe0\x7e\xe9\x28\x9c";
/// The kind of a stream with sound.
const SOUND: Name = *b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";
/// The kind of protection from errors where packets are mixed.
const SPREAD: Name = *b"\x50\xcd\xc3\xbf\x8f\x61\xcf\x11\x8b\xb2\x00\xaa\x00\xb4\xe2\x20";

const LAYOUT: Layout = Layout { order: Order::Little, name: 16, size: 8, counted: 24, align: 1 };
const CUT_OFF: DecodeError = DecodeError::Invalid("the start of an ASF file is cut off");
const DAMAGED: DecodeError = DecodeError::Invalid("a packet of an ASF file is damaged");
const MISSING: DecodeError = DecodeError::Invalid("a part of an ASF file is missing");

/// An ASF file with a sound in it.
#[derive(Clone, Debug)]
pub(crate) struct AsfFile<'a> {
    /// The settings of the sound, which are the same as in WAV files.
    pub format: &'a [u8],
    /// How long the file is, in units of 100 ns. It is 0 if the file does not say it.
    pub duration: u64,
    stream: Stream,
    packets: &'a [u8],
    packet_size: usize,
}

#[derive(Clone, Copy, Debug)]
struct Stream {
    number: u8,
    spread: Option<Spread>,
}

/// How packets are mixed, so that a gap is only a small gap in each of them.
#[derive(Clone, Copy, Debug)]
struct Spread {
    /// How many packets are mixed.
    span: usize,
    packet: usize,
    chunk: usize,
}

fn field(data: &[u8], start: usize, size: usize) -> Result<usize> {
    let number = Order::Little.field(data, start, size).ok_or(CUT_OFF)?;
    Ok(usize::try_from(number).unwrap_or(usize::MAX))
}

impl<'a> AsfFile<'a> {
    pub fn is_asf(file: &[u8]) -> bool {
        file.starts_with(&HEADER)
    }

    /// Finds the first sound that `wanted` says yes to, from its settings.
    pub fn new(file: &'a [u8], wanted: impl Fn(&[u8]) -> bool) -> Result<Self> {
        if !Self::is_asf(file) {
            return Err(DecodeError::Invalid("this is not an ASF file"));
        }
        let head = LAYOUT.chunks(file).next().ok_or(CUT_OFF)?;
        let mut reader =
            Head { wanted, packet_size: None, duration: 0, found: None, has_sound: false };
        reader.read(head.data.get(6..).ok_or(CUT_OFF)?)?;
        let (format, stream) = reader.found.ok_or(if reader.has_sound {
            DecodeError::Unsupported("this kind of sound in an ASF file")
        } else {
            DecodeError::Invalid("an ASF file has no sound")
        })?;
        let packet_size = reader.packet_size.ok_or(CUT_OFF)?;
        let after = LAYOUT.chunks(file).skip(1);
        let data = after.into_iter().find(|chunk| chunk.name == DATA).ok_or(CUT_OFF)?;
        // Programs that are not done with a file leave the size empty.
        let content = if data.size <= 50 { data.rest } else { data.data };
        let packets = content.get(26..).unwrap_or(&[]);
        Ok(AsfFile { format, duration: reader.duration, stream, packets, packet_size })
    }

    /// The packets of the sound. After an error it goes on with the next one.
    pub fn packets(&self) -> impl Iterator<Item = Result<Vec<u8>>> + '_ {
        let mut packets = self.packets.chunks(self.packet_size);
        let mut collector = Collector { stream: self.stream, now: None, done: Vec::new() };
        let mut is_over = false;
        std::iter::from_fn(move || {
            while collector.done.is_empty() && !is_over {
                match packets.next() {
                    Some(packet) => {
                        if let Err(error) = collector.read(packet) {
                            collector.now = None;
                            collector.done.push(Err(error));
                        }
                    }
                    None => {
                        is_over = true;
                        collector.end();
                    }
                }
                collector.done.reverse();
            }
            collector.done.pop()
        })
    }
}

/// Reads the parts at the start of the file.
struct Head<'a, F> {
    wanted: F,
    packet_size: Option<usize>,
    duration: u64,
    found: Option<(&'a [u8], Stream)>,
    has_sound: bool,
}

impl<'a, F: Fn(&[u8]) -> bool> Head<'a, F> {
    fn read(&mut self, parts: &'a [u8]) -> Result<()> {
        for part in LAYOUT.chunks(parts) {
            match part.name.try_into().unwrap() {
                FILE => {
                    let size = field(part.data, 68, 4)?;
                    if size == 0 {
                        return Err(DecodeError::Invalid("an ASF file has empty packets"));
                    }
                    self.packet_size = Some(size);
                    // The time to wait before the start, in ms, counts for the duration.
                    let (duration, wait) = (field(part.data, 40, 8)?, field(part.data, 56, 8)?);
                    let wait = (wait as u64).saturating_mul(10_000);
                    self.duration = (duration as u64).saturating_sub(wait);
                }
                STREAM => self.read_stream(part.data)?,
                EXTENSION => {
                    for part in LAYOUT.chunks(part.data.get(22..).unwrap_or(&[])) {
                        if part.name == MORE_STREAM {
                            self.read_more(part.data)?;
                        }
                    }
                }
                PROTECTION | MORE_PROTECTION => {
                    return Err(DecodeError::Unsupported("a file with copy protection"));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads more settings of a stream. The usual ones can be at their end.
    fn read_more(&mut self, data: &'a [u8]) -> Result<()> {
        let mut at = 64;
        for _ in 0..field(data, 60, 2)? {
            at += 4 + field(data, at + 2, 2)?;
        }
        for _ in 0..field(data, 62, 2)? {
            at = at.saturating_add(22).saturating_add(field(data, at + 18, 4)?);
            if at > data.len() {
                return Err(CUT_OFF);
            }
        }
        for part in LAYOUT.chunks(data.get(at..).unwrap_or(&[])) {
            if part.name == STREAM {
                self.read_stream(part.data)?;
            }
        }
        Ok(())
    }

    fn read_stream(&mut self, data: &'a [u8]) -> Result<()> {
        if self.found.is_some() || data.get(..16) != Some(&SOUND) {
            return Ok(());
        }
        self.has_sound = true;
        let (size, protection) = (field(data, 40, 4)?, field(data, 44, 4)?);
        let flags = field(data, 48, 2)?;
        let content = data.get(54..).ok_or(CUT_OFF)?;
        let (format, content) = content.split_at_checked(size).ok_or(CUT_OFF)?;
        if !(self.wanted)(format) {
            return Ok(());
        }
        let is_spread = data[16..32] == SPREAD && protection >= 5;
        let spread = is_spread.then(|| {
            let field = |start, size| field(content, start, size);
            Ok(Spread { span: field(0, 1)?, packet: field(1, 2)?, chunk: field(3, 2)? })
        });
        let spread = spread.transpose()?.filter(|spread| {
            spread.span > 1
                && spread.chunk > 0
                && spread.packet > spread.chunk
                && spread.packet.is_multiple_of(spread.chunk)
        });
        self.found = Some((format, Stream { number: flags as u8 & 0x7f, spread }));
        Ok(())
    }
}

/// Puts packets of the sound together. They can be in pieces, and pieces of other streams can be
/// between them.
struct Collector {
    stream: Stream,
    /// The packet that is not complete yet: its number, its size and what is there.
    now: Option<(usize, usize, Vec<u8>)>,
    done: Vec<Result<Vec<u8>>>,
}

/// Reads bytes of a packet of the file.
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, size: usize) -> Result<&'a [u8]> {
        let (now, rest) = self.0.split_at_checked(size).ok_or(DAMAGED)?;
        self.0 = rest;
        Ok(now)
    }

    fn number(&mut self, size: usize) -> Result<usize> {
        Ok(Order::Little.number(self.take(size)?) as usize)
    }

    /// Reads a number with a size from two bits.
    fn sized(&mut self, kind: usize) -> Result<usize> {
        self.number([0, 1, 2, 4][kind & 3])
    }
}

impl Collector {
    fn read(&mut self, packet: &[u8]) -> Result<()> {
        let mut bytes = Bytes(packet);
        let mut kinds = bytes.number(1)?;
        if kinds & 0x80 != 0 {
            if kinds & 0x60 != 0 {
                return Err(DAMAGED);
            }
            bytes.take(kinds & 15)?;
            kinds = bytes.number(1)?;
        }
        let sizes = bytes.number(1)?;
        let length = bytes.sized(kinds >> 5)?;
        bytes.sized(kinds >> 1)?;
        let padding = bytes.sized(kinds >> 3)?;
        bytes.take(6)?;
        // A packet can say that it is shorter than all others. The rest is padding.
        let unused = if length > 0 { packet.len().saturating_sub(length) } else { 0 };
        let end = bytes.0.len().checked_sub(padding.saturating_add(unused)).ok_or(DAMAGED)?;
        bytes.0 = &bytes.0[..end];
        let has_many = kinds & 1 != 0;
        let count = if has_many { bytes.number(1)? } else { 1 };
        for _ in 0..count & 0x3f {
            let stream = bytes.sized(sizes >> 6)? & 0x7f;
            let number = bytes.sized(sizes >> 4)?;
            let offset = bytes.sized(sizes >> 2)?;
            let head = bytes.sized(sizes)?;
            let head = bytes.take(head)?;
            let size = if has_many { bytes.sized(count >> 6)? } else { bytes.0.len() };
            let piece = bytes.take(size)?;
            if stream != usize::from(self.stream.number) {
                continue;
            }
            if head.len() == 1 {
                // Many small packets, each with one byte for its size
                let mut pieces = Bytes(piece);
                while !pieces.0.is_empty() {
                    let size = pieces.number(1)?;
                    let packet = pieces.take(size)?.to_vec();
                    self.finish(packet);
                }
                continue;
            }
            let whole = match head.get(..4) {
                Some(size) => Order::Little.number(size) as usize,
                None => piece.len(),
            };
            self.add(number, whole, offset, piece);
        }
        Ok(())
    }

    fn add(&mut self, number: usize, whole: usize, offset: usize, piece: &[u8]) {
        if offset == 0 {
            self.end();
            self.now = Some((number, whole, Vec::new()));
        }
        match &mut self.now {
            Some((now, size, data)) if *now == number && data.len() == offset => {
                data.extend_from_slice(piece);
                if data.len() >= *size {
                    data.truncate(*size);
                    let packet = std::mem::take(data);
                    self.now = None;
                    self.finish(packet);
                }
            }
            // The start of this one is missing, which was already an error.
            None => {}
            Some(_) => self.end(),
        }
    }

    /// Gives up on a packet that is not complete.
    fn end(&mut self) {
        if self.now.take().is_some() {
            self.done.push(Err(MISSING));
        }
    }

    fn finish(&mut self, packet: Vec<u8>) {
        self.done.push(Ok(match self.stream.spread {
            Some(spread) => spread.sort(packet),
            None => packet,
        }));
    }
}

impl Spread {
    /// Puts the mixed pieces of some packets back in order.
    fn sort(self, mixed: Vec<u8>) -> Vec<u8> {
        if mixed.len() != self.packet * self.span {
            return mixed;
        }
        let columns = self.packet / self.chunk;
        let mut sorted = Vec::with_capacity(mixed.len());
        for i in 0..mixed.len() / self.chunk {
            let from = (i / self.span + i % self.span * columns) * self.chunk;
            sorted.extend_from_slice(&mixed[from..from + self.chunk]);
        }
        sorted
    }
}
