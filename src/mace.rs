//! MACE, which old Macintosh computers used to make sound three or six times smaller.
//!
//! AIFF-C files with it are read by [`aiff`](crate::aiff), and packets from other containers by
//! [`Decoder`].

use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use crate::pcm::BlockDecoder;

/// The two kinds of MACE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// MACE 3:1, where two bytes have six samples.
    Three,
    /// MACE 6:1, where one byte has six samples.
    Six,
}

impl Kind {
    /// The bytes that one channel has before those of the next one.
    fn size(self) -> usize {
        match self {
            Kind::Three => 2,
            Kind::Six => 1,
        }
    }
}

/// The samples in the bytes of one channel.
const SAMPLES: usize = 6;

/// How many times the bytes of all channels are decoded at once in files.
const GROUPS: usize = 512;

/// Decodes packets of any length. Each one goes on from the one before.
#[derive(Clone, Debug)]
pub struct Decoder {
    kind: Kind,
    sample_rate: u32,
    /// In the order in which the channels are stored.
    stored: Vec<Speaker>,
    speakers: Vec<Speaker>,
    states: Vec<State>,
}

impl Decoder {
    /// Makes a decoder for channels that are stored in the order of `speakers`.
    pub fn new(kind: Kind, sample_rate: u32, speakers: &[Speaker]) -> Result<Self> {
        if speakers.is_empty() {
            return Err(DecodeError::Invalid("there are no channels"));
        }
        Ok(Decoder {
            kind,
            sample_rate,
            stored: speakers.to_vec(),
            speakers: Speaker::sorted(speakers),
            states: vec![State::default(); speakers.len()],
        })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The bytes that belong together: those for six samples of all channels.
    pub fn block(&self) -> usize {
        self.kind.size() * self.stored.len()
    }

    /// Forgets the last packet. Use this before a packet from another place of the stream.
    pub fn reset(&mut self) {
        self.states.fill(State::default());
    }

    /// Decodes any number of whole [blocks](Self::block). If the last one is cut off, it is left out.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        let size = self.kind.size();
        let mut channels = vec![Vec::new(); self.stored.len()];
        for block in packet.chunks_exact(self.block()) {
            let states = self.states.iter_mut().zip(&mut channels);
            for (bytes, (state, channel)) in block.chunks_exact(size).zip(states) {
                for &byte in bytes {
                    match self.kind {
                        Kind::Three => state.three(byte, channel),
                        Kind::Six => state.six(byte, channel),
                    }
                }
            }
        }
        Ok(Frame::from_whole(self.sample_rate, &self.stored, &channels, 16))
    }
}

/// What a channel knows from the samples before.
#[derive(Clone, Copy, Debug, Default)]
struct State {
    /// How large the changes are. The upper bits are the row in the tables.
    size: i32,
    level: i32,
    /// How much of the level stays, for the second kind.
    share: i32,
    /// The last two samples at half their size, for the second kind.
    last: i32,
    before: i32,
}

impl State {
    /// What a code with three bits stands for, or one with two bits.
    fn change(&mut self, code: u8, is_short: bool) -> i32 {
        // The codes in the upper half are the negative ones, from the largest to the smallest.
        let all = if is_short { 3 } else { 7 };
        let is_negative = code > all / 2;
        let place = usize::from(if is_negative { all - code } else { code });
        let row = (self.size >> 4) as usize & 127;
        let (change, growth) = if is_short {
            (SHORT[row][place], [-18, 140][place])
        } else {
            (LONG[row][place], [-13, 8, 76, 222][place])
        };
        self.size = (self.size + growth - (self.size >> 5)).max(0);
        let change = i32::from(change);
        if is_negative {
            -1 - change
        } else {
            change
        }
    }

    fn three(&mut self, byte: u8, output: &mut Vec<i32>) {
        for (code, is_short) in [(byte & 7, false), (byte >> 3 & 3, true), (byte >> 5, false)] {
            let sample = limit(self.level + self.change(code, is_short));
            self.level = sample - (sample >> 3);
            output.push(sample);
        }
    }

    fn six(&mut self, byte: u8, output: &mut Vec<i32>) {
        for (code, is_short) in [(byte >> 5, false), (byte >> 3 & 3, true), (byte & 7, false)] {
            let change = self.change(code, is_short);
            let is_same_side = (self.last < 0) == (change < 0);
            self.share = (self.share + if is_same_side { 506 } else { -314 }).clamp(-32767, 32767);
            let sample = limit(self.level + change);
            self.level = (sample * self.share) >> 15;
            // Only every second sample is stored, and the filter makes the others.
            let sample = sample >> 1;
            let bend = (self.before - sample) >> 2;
            output.push((self.last + self.before - bend).clamp(-0x8000, 0x7fff));
            output.push((self.last + sample + bend).clamp(-0x8000, 0x7fff));
            (self.before, self.last) = (self.last, sample);
        }
    }
}

/// Limits a sample to 16 bits. The original does not go to the lowest value if it is too low.
fn limit(sample: i32) -> i32 {
    match sample {
        ..-0x8000 => -0x7fff,
        _ => sample.min(0x7fff),
    }
}

impl BlockDecoder for Decoder {
    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    fn stored_speakers(&self) -> &[Speaker] {
        &self.stored
    }

    fn block(&self) -> usize {
        Decoder::block(self).saturating_mul(GROUPS)
    }

    fn samples_in(&self, size: usize) -> usize {
        size / Decoder::block(self) * SAMPLES
    }

    fn decode(&mut self, packet: &[u8]) -> Result<Frame> {
        Decoder::decode(self, packet)
    }
}

// These two tables were worked out from the output of FFmpeg for made-up packets.

/// What the codes with three bits stand for, without the negative ones.
const LONG: [[i16; 4]; 128] = [
    [37, 116, 206, 330],
    [39, 121, 216, 346],
    [41, 127, 225, 361],
    [42, 132, 235, 377],
    [44, 137, 245, 392],
    [46, 144, 256, 410],
    [48, 150, 267, 428],
    [51, 157, 280, 449],
    [53, 165, 293, 470],
    [55, 172, 306, 490],
    [58, 179, 319, 511],
    [60, 187, 333, 534],
    [63, 195, 348, 557],
    [66, 205, 364, 583],
    [69, 214, 380, 609],
    [72, 223, 396, 635],
    [75, 233, 414, 663],
    [79, 244, 433, 694],
    [82, 254, 453, 725],
    [86, 265, 472, 756],
    [90, 278, 495, 792],
    [94, 290, 516, 826],
    [98, 303, 538, 862],
    [102, 316, 562, 901],
    [107, 331, 588, 942],
    [112, 345, 614, 983],
    [117, 361, 641, 1027],
    [122, 377, 670, 1074],
    [127, 394, 701, 1123],
    [133, 411, 732, 1172],
    [139, 430, 764, 1224],
    [145, 449, 799, 1280],
    [152, 469, 835, 1337],
    [159, 490, 872, 1397],
    [166, 512, 911, 1459],
    [173, 535, 951, 1523],
    [181, 558, 993, 1590],
    [189, 584, 1038, 1663],
    [197, 610, 1085, 1738],
    [206, 637, 1133, 1815],
    [215, 665, 1183, 1895],
    [225, 695, 1237, 1980],
    [235, 726, 1291, 2068],
    [246, 759, 1349, 2161],
    [257, 792, 1409, 2257],
    [268, 828, 1472, 2357],
    [280, 865, 1538, 2463],
    [293, 903, 1606, 2572],
    [306, 944, 1678, 2688],
    [319, 986, 1753, 2807],
    [334, 1030, 1832, 2933],
    [349, 1076, 1914, 3065],
    [364, 1124, 1999, 3202],
    [380, 1174, 2088, 3344],
    [398, 1227, 2182, 3494],
    [415, 1281, 2278, 3649],
    [434, 1339, 2380, 3811],
    [453, 1398, 2486, 3982],
    [473, 1461, 2598, 4160],
    [495, 1526, 2714, 4346],
    [517, 1594, 2835, 4540],
    [540, 1665, 2961, 4741],
    [564, 1740, 3093, 4953],
    [589, 1818, 3232, 5175],
    [615, 1898, 3375, 5405],
    [643, 1984, 3527, 5647],
    [671, 2072, 3683, 5898],
    [701, 2164, 3848, 6161],
    [733, 2261, 4020, 6438],
    [766, 2362, 4199, 6724],
    [800, 2467, 4386, 7024],
    [836, 2578, 4583, 7339],
    [873, 2692, 4786, 7664],
    [912, 2813, 5001, 8008],
    [952, 2938, 5223, 8364],
    [995, 3070, 5457, 8739],
    [1039, 3207, 5701, 9129],
    [1086, 3350, 5956, 9537],
    [1134, 3499, 6220, 9960],
    [1185, 3655, 6497, 10404],
    [1238, 3818, 6788, 10869],
    [1293, 3989, 7091, 11355],
    [1351, 4166, 7407, 11861],
    [1411, 4352, 7738, 12390],
    [1474, 4547, 8084, 12946],
    [1540, 4750, 8444, 13522],
    [1609, 4962, 8821, 14126],
    [1680, 5183, 9215, 14756],
    [1756, 5415, 9626, 15415],
    [1834, 5657, 10057, 16104],
    [1916, 5909, 10505, 16822],
    [2001, 6173, 10975, 17574],
    [2091, 6448, 11463, 18356],
    [2184, 6736, 11974, 19175],
    [2282, 7037, 12510, 20032],
    [2383, 7351, 13068, 20926],
    [2490, 7679, 13652, 21861],
    [2601, 8021, 14260, 22834],
    [2717, 8380, 14897, 23854],
    [2838, 8753, 15561, 24918],
    [2965, 9144, 16256, 26031],
    [3097, 9553, 16982, 27193],
    [3236, 9979, 17740, 28407],
    [3380, 10424, 18532, 29675],
    [3531, 10890, 19359, 31000],
    [3688, 11375, 20222, 32382],
    [3853, 11883, 21125, 32767],
    [4025, 12414, 22069, 32767],
    [4205, 12967, 23053, 32767],
    [4392, 13546, 24082, 32767],
    [4589, 14151, 25157, 32767],
    [4793, 14783, 26280, 32767],
    [5007, 15442, 27452, 32767],
    [5231, 16132, 28678, 32767],
    [5464, 16851, 29957, 32767],
    [5708, 17603, 31294, 32767],
    [5963, 18389, 32691, 32767],
    [6229, 19210, 32767, 32767],
    [6507, 20067, 32767, 32767],
    [6797, 20963, 32767, 32767],
    [7101, 21899, 32767, 32767],
    [7418, 22876, 32767, 32767],
    [7749, 23897, 32767, 32767],
    [8095, 24964, 32767, 32767],
    [8456, 26078, 32767, 32767],
    [8833, 27242, 32767, 32767],
    [9228, 28457, 32767, 32767],
    [9639, 29727, 32767, 32767],
];

/// What the codes with two bits stand for, without the negative ones.
const SHORT: [[i16; 2]; 128] = [
    [64, 216],
    [67, 226],
    [70, 236],
    [74, 246],
    [77, 257],
    [80, 268],
    [84, 280],
    [88, 294],
    [92, 307],
    [96, 321],
    [100, 334],
    [104, 350],
    [109, 365],
    [114, 382],
    [119, 399],
    [124, 416],
    [130, 434],
    [136, 454],
    [142, 475],
    [148, 495],
    [155, 519],
    [162, 541],
    [169, 564],
    [176, 590],
    [185, 617],
    [193, 644],
    [201, 673],
    [210, 703],
    [220, 735],
    [230, 767],
    [240, 801],
    [251, 838],
    [262, 876],
    [274, 914],
    [286, 955],
    [299, 997],
    [312, 1041],
    [326, 1089],
    [341, 1138],
    [356, 1188],
    [372, 1241],
    [388, 1297],
    [406, 1354],
    [424, 1415],
    [443, 1478],
    [462, 1544],
    [483, 1613],
    [505, 1684],
    [527, 1760],
    [551, 1838],
    [576, 1921],
    [601, 2007],
    [628, 2097],
    [656, 2190],
    [686, 2288],
    [716, 2389],
    [748, 2496],
    [781, 2607],
    [816, 2724],
    [853, 2846],
    [891, 2973],
    [930, 3104],
    [972, 3243],
    [1016, 3389],
    [1061, 3539],
    [1108, 3698],
    [1158, 3862],
    [1209, 4035],
    [1264, 4216],
    [1320, 4403],
    [1379, 4599],
    [1441, 4806],
    [1505, 5019],
    [1572, 5244],
    [1642, 5477],
    [1715, 5722],
    [1792, 5978],
    [1872, 6245],
    [1955, 6522],
    [2043, 6813],
    [2134, 7118],
    [2229, 7436],
    [2329, 7767],
    [2432, 8114],
    [2541, 8477],
    [2655, 8854],
    [2773, 9250],
    [2897, 9663],
    [3026, 10094],
    [3162, 10546],
    [3303, 11016],
    [3450, 11508],
    [3604, 12020],
    [3765, 12556],
    [3933, 13118],
    [4108, 13703],
    [4292, 14315],
    [4483, 14953],
    [4683, 15621],
    [4892, 16318],
    [5111, 17046],
    [5339, 17807],
    [5577, 18602],
    [5826, 19433],
    [6086, 20300],
    [6358, 21205],
    [6642, 22152],
    [6938, 23141],
    [7248, 24173],
    [7571, 25252],
    [7909, 26380],
    [8262, 27557],
    [8631, 28786],
    [9016, 30072],
    [9419, 31413],
    [9839, 32767],
    [10278, 32767],
    [10737, 32767],
    [11216, 32767],
    [11717, 32767],
    [12240, 32767],
    [12786, 32767],
    [13356, 32767],
    [13953, 32767],
    [14576, 32767],
    [15226, 32767],
    [15906, 32767],
    [16615, 32767],
];
