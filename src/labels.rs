//! The list of speakers in CAF and AIFF files. It is the one of Core Audio.

use crate::chunks::Order;
use crate::frame::Speaker;

/// Reads the list. There is none if the file does not name the speakers.
pub(crate) fn read(content: &[u8]) -> Option<Vec<Speaker>> {
    let field = |start| Order::Big.field(content, start, 4);
    let (tag, mask, count) = (field(0)?, field(4)? as u32, field(8)? as usize);
    let labels: Vec<u32> = match tag {
        // Each channel has 20 bytes, which start with its label.
        0 => content.get(12..)?.chunks_exact(20).take(count).map(label).collect(),
        0x1_0000 => return Some(Speaker::named(mask, mask.count_ones() as usize)),
        _ => usual_labels(tag as u32 >> 16)?.to_vec(),
    };
    if labels.is_empty() || (tag != 0 && labels.len() != tag as usize & 0xffff) {
        return None;
    }
    // With speakers behind the listener, the others are more to the side.
    let has_rear = labels.iter().any(|label| matches!(label, 33 | 34));
    Some(labels.into_iter().map(|label| speaker(label, has_rear)).collect())
}

fn label(description: &[u8]) -> u32 {
    Order::Big.number(&description[..4]) as u32
}

fn speaker(label: u32, has_rear: bool) -> Speaker {
    use Speaker::*;
    match label {
        5 if has_rear => SideLeft,
        6 if has_rear => SideRight,
        // These are the bits of the list in WAV files, counted from 1.
        1..=18 => Speaker::named(1 << (label - 1), 1)[0],
        33 => BackLeft,
        34 => BackRight,
        35 => WideLeft,
        36 => WideRight,
        37 => LowFrequency2,
        // Two channels that belong together, and headphones
        38 | 301 => FrontLeft,
        39 | 302 => FrontRight,
        42 => FrontCenter,
        _ => Unknown,
    }
}

/// The labels of the lists that have a number of their own.
fn usual_labels(list: u32) -> Option<&'static [u32]> {
    const L: u32 = 1;
    const R: u32 = 2;
    const C: u32 = 3;
    const LFE: u32 = 4;
    const LS: u32 = 5;
    const RS: u32 = 6;
    const LC: u32 = 7;
    const RC: u32 = 8;
    const CS: u32 = 9;
    const RLS: u32 = 33;
    const RRS: u32 = 34;
    Some(match list {
        100 => &[C],
        // Stereo, for headphones, and with other channels mixed in
        101..=103 | 106 => &[L, R],
        108 | 132 => &[L, R, LS, RS],
        109 | 118 => &[L, R, LS, RS, C],
        110 | 139 => &[L, R, LS, RS, C, CS],
        111 => &[L, R, RLS, RRS, C, CS, LS, RS],
        113 => &[L, R, C],
        114 => &[C, L, R],
        115 => &[L, R, C, CS],
        116 => &[C, L, R, CS],
        117 => &[L, R, C, LS, RS],
        119 => &[L, C, R, LS, RS],
        120 => &[C, L, R, LS, RS],
        121 => &[L, R, C, LFE, LS, RS],
        122 => &[L, R, LS, RS, C, LFE],
        123 => &[L, C, R, LS, RS, LFE],
        124 => &[C, L, R, LS, RS, LFE],
        125 => &[L, R, C, LFE, LS, RS, CS],
        126 => &[L, R, C, LFE, LS, RS, LC, RC],
        127 => &[C, LC, RC, L, R, LS, RS, LFE],
        128 => &[L, R, C, LFE, LS, RS, RLS, RRS],
        131 => &[L, R, CS],
        133 => &[L, R, LFE],
        134 => &[L, R, LFE, CS],
        135 => &[L, R, LFE, LS, RS],
        136 => &[L, R, C, LFE],
        137 => &[L, R, C, LFE, CS],
        138 => &[L, R, LS, RS, LFE],
        140 => &[L, R, LS, RS, C, RLS, RRS],
        141 => &[C, L, R, LS, RS, CS],
        142 => &[C, L, R, LS, RS, CS, LFE],
        143 => &[C, L, R, LS, RS, RLS, RRS],
        144 => &[C, L, R, LS, RS, RLS, RRS, CS],
        148 => &[L, R, LS, RS, C, LC, RC],
        149 => &[C, LFE],
        150 => &[L, C, R],
        151 => &[L, C, R, CS],
        152 => &[L, C, R, LFE],
        189 => &[L, R, C, LFE, RLS, RRS, LS, RS],
        _ => return None,
    })
}
