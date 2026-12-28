//! Reads files that are made of parts with a name and a size, as WAV and AIFF are.

/// The order of the bytes in a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Order {
    /// The most significant byte comes first.
    Big,
    Little,
}

impl Order {
    /// Reads a number of up to 8 bytes.
    pub fn number(self, bytes: &[u8]) -> u64 {
        let add = |sum, &byte: &u8| sum << 8 | u64::from(byte);
        match self {
            Order::Big => bytes.iter().fold(0, add),
            Order::Little => bytes.iter().rev().fold(0, add),
        }
    }

    /// Reads a number at a place of `data`, if it is not cut off.
    pub fn field(self, data: &[u8], start: usize, size: usize) -> Option<u64> {
        data.get(start..start + size).map(|bytes| self.number(bytes))
    }
}

/// A part of a file.
pub(crate) struct Chunk<'a> {
    pub name: &'a [u8],
    /// The size that the file says.
    pub size: u64,
    /// The content. It is shorter than the size if the file is cut off.
    pub data: &'a [u8],
    /// Everything after the head of this part, up to the end of the file.
    pub rest: &'a [u8],
}

/// How the parts of a file are stored.
#[derive(Clone, Copy)]
pub(crate) struct Layout {
    pub order: Order,
    /// The bytes of the name, and of the size after it.
    pub name: usize,
    pub size: usize,
    /// The bytes of the head that count for the size.
    pub counted: u64,
    /// Parts start at a multiple of this, counted from the start of the first one.
    pub align: usize,
}

impl Layout {
    /// The parts, up to the end of the file.
    pub fn chunks(self, mut rest: &[u8]) -> impl Iterator<Item = Chunk<'_>> {
        std::iter::from_fn(move || {
            let (name, after) = rest.split_at_checked(self.name)?;
            let (size, after) = after.split_at_checked(self.size)?;
            let size = self.order.number(size);
            let used = usize::try_from(size.saturating_sub(self.counted)).unwrap_or(usize::MAX);
            let data = &after[..used.min(after.len())];
            let end = used.checked_next_multiple_of(self.align).unwrap_or(usize::MAX);
            rest = after.get(end..).unwrap_or(&[]);
            Some(Chunk { name, size, data, rest: after })
        })
    }
}
