//! Tags around the sound of a file.

/// Leaves out an ID3v2 tag at the start of a file.
pub(crate) fn skip_id3(file: &[u8]) -> &[u8] {
    match file {
        [b'I', b'D', b'3', _, _, flags, size @ ..] if size.len() >= 4 => {
            let size = size[..4].iter().fold(0, |sum, &byte| sum << 7 | usize::from(byte & 0x7f));
            let end = if flags >> 4 & 1 == 1 { 20 } else { 10 };
            file.get(size + end..).unwrap_or(&[])
        }
        _ => file,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn id3() {
        assert_eq!(super::skip_id3(b"ID3\x04\0\0\0\0\0\x02abTTA1"), b"TTA1");
        assert_eq!(super::skip_id3(b"ID3\x04\0\0\0\x7f\0\x02ab"), b"");
        assert_eq!(super::skip_id3(b"ID3"), b"ID3");
    }
}
