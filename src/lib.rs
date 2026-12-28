//! Audio decoders in pure Rust, with no dependencies and no unsafe code.

pub mod ac3;
pub mod dts;
pub mod ogg;
pub mod pcm;
pub mod vorbis;
pub mod wav;

mod bits;
mod dct;
mod error;
mod frame;

pub use error::DecodeError;
pub use frame::{Frame, Speaker};
