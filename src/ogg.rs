//! Finds the packets in Ogg files (RFC 3533).

use crate::error::{DecodeError, Result};
use std::borrow::Cow;

/// A packet of an Ogg file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OggPacket<'a> {
    /// The content.
    pub data: Cow<'a, [u8]>,
    /// The stream it belongs to. Files with several streams have a different number for each.
    pub stream: u32,
    /// The position at the end of the page, if this is the last packet that ends there. What it
    /// counts depends on the format.
    pub position: Option<u64>,
    /// Whether it is the last packet of the stream.
    pub last: bool,
}

/// Gives the packets of an Ogg file in memory.
///
/// Damaged pages give an error, and then it goes on with the next page.
#[derive(Clone, Debug)]
pub struct OggReader<'a> {
    file: &'a [u8],
    /// The packets of the page that was read last, in reverse.
    ready: Vec<OggPacket<'a>>,
    /// Packets that go on in another page, by their stream.
    open: Vec<(u32, Vec<u8>)>,
}

/// The size of a page without its table and content.
const HEAD: usize = 27;

const CHECKSUMS: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut value = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            value = value << 1 ^ if value >> 31 == 1 { 0x04c1_1db7 } else { 0 };
            bit += 1;
        }
        table[i] = value;
        i += 1;
    }
    table
};

fn checksum(page: &[u8]) -> u32 {
    page.iter().enumerate().fold(0, |sum, (i, &byte)| {
        // The field for the checksum counts as 0.
        let byte = if (22..26).contains(&i) { 0 } else { byte };
        sum << 8 ^ CHECKSUMS[usize::from((sum >> 24) as u8 ^ byte)]
    })
}

impl<'a> OggReader<'a> {
    /// Reads a file from its start.
    pub fn new(file: &'a [u8]) -> Self {
        OggReader { file, ready: Vec::new(), open: Vec::new() }
    }

    /// Reads the next page. There is none at the end of the file.
    fn page(&mut self) -> Option<Result<()>> {
        let Some(start) = self.file.windows(4).position(|bytes| bytes == b"OggS") else {
            self.file = &[];
            return None;
        };
        let page = &self.file[start..];
        // Damage is only skipped as far as another page could start.
        self.file = &page[4..];
        let sizes = page.get(HEAD - 1).and_then(|&count| page.get(HEAD..HEAD + usize::from(count)));
        let content = sizes.and_then(|sizes| {
            let start = HEAD + sizes.len();
            page.get(start..start + sizes.iter().map(|&size| usize::from(size)).sum::<usize>())
        });
        let (Some(sizes), Some(mut content)) = (sizes, content) else {
            return Some(Err(DecodeError::Invalid("an Ogg page is cut off")));
        };
        let size = HEAD + sizes.len() + content.len();
        let number = |start: usize| u32::from_le_bytes(page[start..start + 4].try_into().unwrap());
        if page[4] != 0 || checksum(&page[..size]) != number(22) {
            return Some(Err(DecodeError::Invalid("an Ogg page is damaged")));
        }
        self.file = &page[size..];

        let (flags, stream) = (page[5], number(14));
        let position = u64::from(number(10)) << 32 | u64::from(number(6));
        let open = self.open.iter().position(|open| open.0 == stream);
        let mut before = open.map(|i| self.open.swap_remove(i).1);
        // The first packet goes on from the page before, but that page may be lost.
        let mut lost = flags & 1 == 1 && before.is_none();
        if flags & 1 == 0 {
            before = None;
        }
        let mut packets = Vec::new();
        let mut length = 0;
        for &size in sizes {
            length += usize::from(size);
            if size < 255 {
                let (packet, rest) = content.split_at(length);
                (content, length) = (rest, 0);
                let data = match before.take() {
                    Some(mut before) => {
                        before.extend_from_slice(packet);
                        Cow::Owned(before)
                    }
                    None => Cow::Borrowed(packet),
                };
                if !std::mem::take(&mut lost) {
                    packets.push(OggPacket { data, stream, position: None, last: false });
                }
            }
        }
        if sizes.last() == Some(&255) && !lost {
            let mut before = before.unwrap_or_default();
            before.extend_from_slice(content);
            self.open.push((stream, before));
        }
        if let Some(packet) = packets.last_mut() {
            packet.position = Some(position).filter(|&position| position != u64::MAX);
            packet.last = flags & 4 != 0;
        }
        packets.reverse();
        self.ready = packets;
        Some(Ok(()))
    }
}

impl<'a> Iterator for OggReader<'a> {
    type Item = Result<OggPacket<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        while self.ready.is_empty() {
            if let Err(error) = self.page()? {
                return Some(Err(error));
            }
        }
        self.ready.pop().map(Ok)
    }
}
