//! The codes for lines that are mostly 0. WMA Standard and Professional have the same kind.

use crate::codes::Codes;

/// The codes of the coefficients, as `length + 32 · value`.
pub(crate) struct Coefficients {
    /// The value 0 is for numbers without a code, and 1 is the end. After them come the pairs of a
    /// run of zeros and a level, from the lowest level and the shortest run.
    pub codes: &'static [u16],
    /// How many different runs each level has, from level 1.
    pub runs: &'static [u16],
}

/// What a code means.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum Step {
    #[default]
    End,
    /// The numbers come without a code.
    Direct,
    /// Some zeros, and then this level or its negative.
    Level { zeros: u16, level: u16 },
}

/// Takes the length and the value out of codes.
pub(crate) fn unpack(codes: &[u16]) -> impl Iterator<Item = (u32, u16)> + '_ {
    codes.iter().map(|code| (u32::from(code % 32), code / 32))
}

impl Coefficients {
    pub fn codes(&self) -> Codes<Step> {
        let mut steps = vec![Step::Direct, Step::End];
        for (level, &runs) in (1..).zip(self.runs) {
            steps.extend((0..runs).map(|zeros| Step::Level { zeros, level }));
        }
        // The largest table has a last code that is never used.
        let step = |value| steps.get(usize::from(value)).copied().unwrap_or_default();
        Codes::new(unpack(self.codes).map(|(length, value)| (length, step(value))))
    }
}
