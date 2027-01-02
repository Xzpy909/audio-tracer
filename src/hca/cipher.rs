//! The encryption of packets. Each byte stands for another one.

/// The bytes 0 and 255 always stand for themselves.
fn with_ends(mut others: impl Iterator<Item = u8>) -> [u8; 256] {
    std::array::from_fn(|i| match i {
        0 => 0,
        255 => 255,
        _ => others.next().unwrap_or(0),
    })
}

/// The one that is the same in all files.
pub(super) fn without_key() -> [u8; 256] {
    let mut value = 0u8;
    with_ends(std::iter::from_fn(move || loop {
        value = value.wrapping_mul(13).wrapping_add(11);
        if !matches!(value, 0 | 255) {
            return Some(value);
        }
    }))
}

/// The one for a key with 56 bits.
pub(super) fn with_key(key: u64) -> [u8; 256] {
    let k = key.saturating_sub(1).to_le_bytes();
    let rows = half(k[0]);
    let seeds = [
        k[1],
        k[1] ^ k[6],
        k[2] ^ k[3],
        k[2],
        k[2] ^ k[1],
        k[3] ^ k[4],
        k[3],
        k[3] ^ k[2],
        k[4] ^ k[5],
        k[4],
        k[4] ^ k[3],
        k[5] ^ k[6],
        k[5],
        k[5] ^ k[4],
        k[6] ^ k[1],
        k[6],
    ];
    let columns = seeds.map(half);
    let places = (1..=256).map(|i| 17 * i % 256);
    let bytes = places.map(|place| rows[place / 16] << 4 | columns[place / 16][place % 16]);
    with_ends(bytes.filter(|byte| !matches!(byte, 0 | 255)))
}

/// An order of the numbers with four bits.
fn half(key: u8) -> [u8; 16] {
    let (factor, step) = ((key & 1) << 3 | 5, key & 14 | 1);
    let mut value = key >> 4;
    std::array::from_fn(|_| {
        value = value.wrapping_mul(factor).wrapping_add(step) & 15;
        value
    })
}
