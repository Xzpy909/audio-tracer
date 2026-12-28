//! Puts a frame together that goes on in the next packet.

use crate::bits::BitReader;
use crate::error::Result;

/// The bits of a frame from different packets.
#[derive(Clone, Debug, Default)]
pub(crate) struct Joined {
    data: Vec<u8>,
    /// How many bits of the last byte are used, from 1 to 8. It is 0 if there is nothing.
    used: u32,
}

impl Joined {
    pub fn clear(&mut self) {
        self.data.clear();
        self.used = 0;
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Whether all bits are 0.
    pub fn is_zero(&self) -> bool {
        self.data.iter().all(|&byte| byte == 0)
    }

    /// The number of bits.
    pub fn len(&self) -> usize {
        (self.data.len() * 8 + self.used as usize).saturating_sub(8)
    }

    /// Moves the next `count` bits to the end of the ones that are here.
    pub fn add(&mut self, bits: &mut BitReader, count: usize) -> Result<()> {
        // Up to the end of the last byte, then whole bytes
        let first = count.min((8 - self.used) as usize % 8) as u32;
        if first > 0 {
            let part = bits.bits(first)?;
            *self.data.last_mut().unwrap() |= (part << (8 - self.used - first)) as u8;
            self.used += first;
        }
        let left = count - first as usize;
        for _ in 0..left / 8 {
            self.data.push(bits.bits(8)? as u8);
        }
        let last = (left % 8) as u32;
        if last > 0 {
            self.data.push((bits.bits(last)? << (8 - last)) as u8);
        }
        if left > 0 {
            self.used = if last > 0 { last } else { 8 };
        }
        Ok(())
    }

    /// Reads the bits. Up to 7 bits after the last one are 0.
    pub fn bits(&self) -> BitReader<'_> {
        BitReader::new(&self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_bits_in_parts() {
        let data: Vec<u8> = (0..40).map(|i: u32| (i * i * 37 + 11) as u8).collect();
        for sizes in [[3, 4, 1, 50], [0, 8, 9, 7], [13, 1, 1, 64], [8, 3, 0, 5]] {
            let (mut from, mut joined) = (BitReader::new(&data), Joined::default());
            for size in sizes {
                joined.add(&mut from, size).unwrap();
            }
            assert_eq!(joined.len(), sizes.iter().sum());
            let (mut a, mut b) = (BitReader::new(&data), joined.bits());
            for _ in 0..joined.len() {
                assert_eq!(a.flag().unwrap(), b.flag().unwrap());
            }
        }
    }
}
