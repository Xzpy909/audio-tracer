//! Vorbis in Ogg files.

use super::Decoder;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::ogg::OggReader;

/// An Ogg file with Vorbis in memory.
///
/// If the file has other streams as well, they are left out. If several streams come after each
/// other, the ones after the first are left out too.
#[derive(Clone, Debug)]
pub struct OggFile<'a> {
    /// The packets after the settings.
    reader: OggReader<'a>,
    stream: u32,
    decoder: Decoder,
    tags: Tags,
}

struct Frames<'a> {
    reader: OggReader<'a>,
    stream: u32,
    decoder: Decoder,
    /// How many samples came before, as far as it is known.
    position: Option<u64>,
    /// Frames of the first page. Only its end tells where the sound starts.
    first: Vec<Frame>,
    /// Frames that are ready, in reverse.
    ready: Vec<Frame>,
    ended: bool,
}

/// The tags of a file, such as its title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tags {
    /// The program that made the file.
    pub vendor: String,
    /// Names and their values, in the order of the file. A name can be there several times.
    pub entries: Vec<(String, String)>,
}

impl Tags {
    /// The first value of a tag. It does not matter if the letters of the name are large or small.
    pub fn get(&self, name: &str) -> Option<&str> {
        let mut entries = self.entries.iter();
        entries.find(|entry| entry.0.eq_ignore_ascii_case(name)).map(|entry| entry.1.as_str())
    }

    /// Reads the second packet of a stream. If it is damaged, the tags up to there are kept.
    fn read(packet: &[u8]) -> Self {
        let mut rest = packet.strip_prefix(b"\x03vorbis").unwrap_or(&[]);
        let number = |rest: &mut &[u8]| -> Option<usize> {
            let (bytes, after) = rest.split_first_chunk()?;
            *rest = after;
            Some(u32::from_le_bytes(*bytes) as usize)
        };
        let text = |rest: &mut &[u8]| -> Option<String> {
            let size = number(rest)?;
            let (text, after) = rest.split_at_checked(size)?;
            *rest = after;
            Some(String::from_utf8_lossy(text).into_owned())
        };
        let mut tags = Tags { vendor: text(&mut rest).unwrap_or_default(), entries: Vec::new() };
        rest = rest.get(4..).unwrap_or(&[]);
        while let Some(entry) = text(&mut rest) {
            if let Some((name, value)) = entry.split_once('=') {
                tags.entries.push((name.to_owned(), value.to_owned()));
            }
        }
        tags
    }
}

impl<'a> OggFile<'a> {
    /// Reads the start of a file.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let mut reader = OggReader::new(file);
        let mut stream = None;
        let mut packets = Vec::new();
        while packets.len() < 3 {
            let packet = reader.next().ok_or(DecodeError::Invalid("this file has no Vorbis"))??;
            if stream.is_none() && packet.data.starts_with(b"\x01vorbis") {
                stream = Some(packet.stream);
            }
            if stream == Some(packet.stream) {
                packets.push(packet.data);
            }
        }
        Ok(OggFile {
            reader,
            stream: stream.expect("there are packets of it"),
            decoder: Decoder::new(&packets[0], &packets[2])?,
            tags: Tags::read(&packets[1]),
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.decoder.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        self.decoder.speakers()
    }

    /// The tags of the file.
    pub fn tags(&self) -> &Tags {
        &self.tags
    }

    /// Decodes the file from the start. After an error it goes on with the next packet.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        Frames {
            reader: self.reader.clone(),
            stream: self.stream,
            decoder: self.decoder.clone(),
            position: None,
            first: Vec::new(),
            ready: Vec::new(),
            ended: false,
        }
    }
}

impl Frames<'_> {
    /// Uses the position at the end of a page to find where the sound starts and ends.
    fn place(&mut self, mut frame: Frame, end: Option<u64>, last: bool) {
        let length = frame.len() as u64;
        let Some(position) = self.position else {
            self.first.push(frame);
            let Some(end) = end else { return };
            let total: u64 = self.first.iter().map(|frame| frame.len() as u64).sum();
            // Too many samples are at the start, unless the whole stream is on this page.
            let mut extra = if last { 0 } else { total.saturating_sub(end) };
            let mut left = if last { end.min(total) } else { total };
            for mut frame in std::mem::take(&mut self.first) {
                let length = frame.len() as u64;
                frame.trim(extra.min(length) as usize, left.min(length) as usize);
                extra = extra.saturating_sub(length);
                left = left.saturating_sub(length);
                self.ready.push(frame);
            }
            self.ready.reverse();
            self.position = Some(end);
            return;
        };
        match end {
            Some(end) if last && end < position + length => {
                frame.trim(0, end.saturating_sub(position) as usize);
                self.position = Some(end);
            }
            Some(end) => self.position = Some(end),
            None => self.position = Some(position + length),
        }
        self.ready.push(frame);
    }
}

impl Iterator for Frames<'_> {
    type Item = Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            while let Some(frame) = self.ready.pop() {
                if !frame.is_empty() {
                    return Some(Ok(frame));
                }
            }
            if self.ended {
                return None;
            }
            let packet = match self.reader.next() {
                Some(Ok(packet)) => packet,
                Some(Err(error)) => {
                    // The next packet does not follow the last one.
                    self.decoder.reset();
                    return Some(Err(error));
                }
                None => {
                    self.ended = true;
                    self.ready = std::mem::take(&mut self.first);
                    self.ready.reverse();
                    continue;
                }
            };
            if packet.stream != self.stream {
                continue;
            }
            self.ended = packet.last;
            let result = self.decoder.decode(&packet.data);
            let error = result.as_ref().err().copied();
            let frame =
                result.unwrap_or_else(|_| Frame::new(self.decoder.sample_rate(), &[], Vec::new()));
            self.place(frame, packet.position, packet.last);
            if let Some(error) = error {
                return Some(Err(error));
            }
        }
    }
}
