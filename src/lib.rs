//! Audio decoders in pure Rust, with no dependencies and no unsafe code.
//!
//! Each format has its own module:
//!
//! - [`wav`] and [`pcm`] for WAV files, and samples without compression
//! - [`ac3`] for AC-3 and E-AC-3, also known as Dolby Digital and Dolby Digital Plus
//! - [`alac`] for ALAC, also known as Apple Lossless
//! - [`dts`] for DTS and lossless DTS-HD, also known as DTS-HD Master Audio
//! - [`mp2`] for MP2, also known as MPEG audio layer II
//! - [`truehd`] for Dolby TrueHD and MLP
//! - [`vorbis`] and [`ogg`] for Vorbis, and the Ogg files that it is mostly in
//!
//! All decoders give a [`Frame`]: the samples of each channel as `f32` from -1 to 1, and the
//! [`Speaker`]s they are for. The channels are always in the order of WAV files. Samples can be
//! louder than 1, so they have to be limited before they become whole numbers. [`Frame::to_i16`]
//! does that.
//!
//! Damaged data gives a [`DecodeError`], and never a panic. The next packet can be decoded
//! afterwards.

pub mod ac3;
pub mod alac;
pub mod dts;
pub mod mp2;
pub mod ogg;
pub mod pcm;
pub mod truehd;
pub mod vorbis;
pub mod wav;

mod bits;
mod dct;
mod error;
mod frame;

pub use error::DecodeError;
pub use frame::{Frame, Speaker};
