//! The noise of WMA Standard, which is in the place of parts that were left out.

/// Makes the same noise as the decoder of Windows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Noise {
    state: u32,
    last: i32,
}

impl Noise {
    pub fn next(&mut self) -> f32 {
        self.state = self.state.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
        let state = self.state as i32;
        let now = (state >> 2).wrapping_add(state >> 4);
        let step = now.wrapping_sub(self.last);
        self.last = now;
        step as f32 * (1.0 / (1 << 29) as f32)
    }
}
