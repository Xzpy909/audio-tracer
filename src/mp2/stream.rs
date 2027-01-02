//! What MP1 and MP2 have in common: the frames and the files.

use super::bands::{read_bands, read_first_bands};
use super::filter::{Filter, History};
use super::header::{Header, Layer, HEADER_SIZE};
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};

/// Decodes the packets of a stream, one after the other.
#[derive(Clone, Debug)]
pub(crate) struct LayerDecoder {
    layer: Layer,
    filter: Filter,
    channels: Vec<History>,
}

const CUT_OFF: DecodeError = DecodeError::Invalid("an MPEG audio frame is cut off");

impl LayerDecoder {
    pub fn new(layer: Layer) -> Self {
        LayerDecoder { layer, filter: Filter::new(), channels: Vec::new() }
    }

    /// Forgets the last packet.
    pub fn reset(&mut self) {
        self.channels.clear();
    }

    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let header = Header::read(&mut BitReader::new(packet), self.layer)?;
        let packet = packet.get(..header.size.unwrap_or(packet.len())).ok_or(CUT_OFF)?;
        self.decode_start(packet).map(|(frame, _)| frame)
    }

    /// Decodes the frame at the start of the data, which can be shorter than its bitrate says. Gives the
    /// bytes that it uses.
    pub fn decode_start(&mut self, data: &[u8]) -> Result<(Frame, usize)> {
        let mut bits = BitReader::new(data);
        let header = Header::read(&mut bits, self.layer)?;
        let channels = match self.layer {
            Layer::One => read_first_bands(&header, &mut bits)?,
            Layer::Two => read_bands(&header, &mut bits)?,
        };

        self.channels.resize_with(header.channels, History::new);
        let mut output = Vec::with_capacity(header.channels);
        for (history, bands) in self.channels.iter_mut().zip(&channels) {
            let mut samples = Vec::with_capacity(bands.len() * bands[0].len());
            for bands in bands {
                self.filter.join(history, bands, &mut samples);
            }
            output.push(samples);
        }
        let frame = Frame::new(header.sample_rate, &Speaker::usual(header.channels), output);
        Ok((frame, bits.position().div_ceil(8)))
    }
}

/// Gives the packets of a file in memory.
#[derive(Clone, Debug)]
pub(crate) struct LayerReader<'a> {
    layer: Layer,
    file: &'a [u8],
    /// The bytes of a frame without a bitrate, and without those that are added to some.
    free_size: Option<usize>,
}

/// The longest frame to look for if there is no bitrate. With the highest ones, they have 1728 bytes.
const MAX_FREE_SIZE: usize = 8192;

impl<'a> LayerReader<'a> {
    pub fn new(layer: Layer, file: &'a [u8]) -> Self {
        let mut file = file;
        if let (Some(b"ID3"), Some(size)) = (file.get(..3), file.get(6..10)) {
            // Only seven bits of each byte are used.
            let size = size.iter().fold(0, |size, byte| size << 7 | usize::from(byte & 0x7f));
            file = file.get(10 + size..).unwrap_or(&[]);
        }
        LayerReader { layer, file, free_size: None }
    }

    fn header(&self, at: usize) -> Option<Header> {
        Header::read(&mut BitReader::new(self.file.get(at..)?), self.layer).ok()
    }

    /// The bytes of the frame at a place, without those that are added to some.
    fn size(&self, at: usize, header: &Header) -> Option<usize> {
        header.size.map(|size| size - header.padding).or(self.free_size).or_else(|| {
            let size = self.measure(at, header)?;
            // If the start of the next frame is damaged, that was the size of two
            let next = at + size + header.padding;
            let size_of_next = self.header(next).and_then(|header| self.measure(next, &header));
            Some(size_of_next.map_or(size, |next| next.min(size)))
        })
    }

    /// Finds the size from where the next two frames start, as a frame without a bitrate does not say it.
    fn measure(&self, at: usize, header: &Header) -> Option<usize> {
        let next = |at| self.header(at).filter(|next| next.is_like(header));
        let end = self.file.len();
        (HEADER_SIZE..MAX_FREE_SIZE).find(|size| {
            let second = at + size + header.padding;
            second == end
                || next(second).is_some_and(|header| {
                    let third = second + size + header.padding;
                    third >= end || next(third).is_some()
                })
        })
    }
}

impl<'a> Iterator for LayerReader<'a> {
    type Item = Result<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        // Old files can have the title at the end.
        if self.file.is_empty() || (self.file.len() == 128 && self.file.starts_with(b"TAG")) {
            return None;
        }
        let error = match Header::read(&mut BitReader::new(self.file), self.layer) {
            Ok(header) => {
                let size = self.size(0, &header);
                if header.bitrate == 0 {
                    self.free_size = size;
                }
                let split = size.and_then(|size| self.file.split_at_checked(size + header.padding));
                if let Some((packet, rest)) = split {
                    self.file = rest;
                    return Some(Ok(packet));
                }
                CUT_OFF
            }
            Err(error) => error,
        };
        self.free_size = None;
        // Go on with the next place that looks like a frame, and has another one after it. The
        // start of a frame is short, so that it can also be there by chance.
        let is_start = |i: &usize| {
            let Some(header) = self.header(*i) else { return false };
            let Some(size) = self.size(*i, &header) else { return false };
            let next = i + size + header.padding;
            next == self.file.len() || self.header(next).is_some_and(|next| next.is_like(&header))
        };
        let next = (1..self.file.len()).find(is_start).unwrap_or(self.file.len());
        self.file = &self.file[next..];
        Some(Err(error))
    }
}
