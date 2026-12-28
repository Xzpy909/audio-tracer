//! Tags around the sound of a file.

/// The size of the ID3v2 tag at the start of the data, if there is one.
pub(crate) fn id3_size(data: &[u8]) -> Option<usize> {
    match data {
        [b'I', b'D', b'3', _, _, flags, size @ ..] => {
            let size = size.first_chunk::<4>()?;
            // Only seven bits of each byte are used.
            if size.iter().any(|&byte| byte >= 0x80) {
                return None;
            }
            let size = size.iter().fold(0, |sum, &byte| sum << 7 | usize::from(byte));
            Some(size + if flags >> 4 & 1 == 1 { 20 } else { 10 })
        }
        _ => None,
    }
}

/// Leaves out an ID3v2 tag at the start of a file.
pub(crate) fn skip_id3(file: &[u8]) -> &[u8] {
    file.get(id3_size(file).unwrap_or(0)..).unwrap_or(&[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id3() {
        assert_eq!(skip_id3(b"ID3\x04\0\0\0\0\0\x02abTTA1"), b"TTA1");
        assert_eq!(skip_id3(b"ID3\x04\0\0\0\x7f\0\x02ab"), b"");
        assert_eq!(skip_id3(b"ID3"), b"ID3");
        assert_eq!(id3_size(b"ID3\x04\0\0\0\0\x02\x01rest"), Some(10 + 257));
        assert_eq!(id3_size(b"ID3\x04\0\x10\0\0\0\x01rest"), Some(21));
        assert_eq!(id3_size(b"ID3\x04\0\0\0\0\0\xff"), None);
    }
}
