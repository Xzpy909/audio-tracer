//! Audio decoders in pure Rust, with no dependencies and no unsafe code.
//!
//! Each format has its own module:
//!
//! - [`wav`], [`aiff`], [`au`] and [`pcm`] for these files, and samples without compression
//! - [`adpcm`] for the ADPCM of Microsoft, of the IMA, of telephones (G.726) and of old computers and consoles
//! - [`ac3`] for AC-3 and E-AC-3, also known as Dolby Digital and Dolby Digital Plus
//! - [`ac4`] for AC-4, a newer format of Dolby for television and streaming
//! - [`adx`], [`ahx`] and [`hca`] for the formats of CRI, which are in many games
//! - [`alac`] for ALAC, also known as Apple Lossless
//! - [`als`] for MPEG-4 ALS, a lossless format
//! - [`amr`] for AMR, the sound of calls on mobile phones, also with wider sound (AMR-WB)
//! - [`ape`] for Monkey's Audio
//! - [`atrac9`] for ATRAC9, a format of Sony for games
//! - [`bink`] and [`smacker`] for the sound of these videos in games
//! - [`caf`] for CAF files, which hold samples without compression, ADPCM, ALAC or other formats
//! - [`cook`] for Cook, a format of RealAudio, and [`real`] for the files
//! - [`dfpwm`] for DFPWM, which has one bit for each sample
//! - [`dsd`] for DSD in DSF and DFF files, also compressed as DST
//! - [`dts`] for DTS and lossless DTS-HD, also known as DTS-HD Master Audio, and most of DTS:X
//! - [`dv`] for the sound of DV tapes and videos
//! - [`g722`] and [`gsm`] for these formats of telephones
//! - [`g7231`], [`g728`] and [`g729`] for these formats of calls
//! - [`games`] for the sound in many kinds of files of games
//! - [`hcom`] for HCOM, sound of old Macintosh computers
//! - [`ilbc`] for iLBC, a format for calls over the internet
//! - [`lc3`] for LC3, the sound of Bluetooth LE Audio, and LC3plus
//! - [`ldac`] for LDAC, the format of Sony for Bluetooth headphones
//! - [`lpcm`] for the samples without compression in DVDs and Blu-ray discs, and [`aob`] for the files of
//!   DVD-Audio
//! - [`mace`] for MACE, a format of old Macintosh computers, in AIFF-C files
//! - [`mp1`] for MP1, also known as MPEG audio layer I
//! - [`mp2`] for MP2, also known as MPEG audio layer II
//! - [`mp3`] for MP3, also known as MPEG audio layer III
//! - [`musepack`] for Musepack
//! - [`s302m`] for the samples without compression in streams of television studios
//! - [`sbc`] for SBC, the sound of Bluetooth headphones
//! - [`shorten`] for Shorten
//! - [`speex`] for Speex, a format for voices from before Opus
//! - [`truehd`] for Dolby TrueHD and MLP
//! - [`tta`] for TTA, also known as True Audio
//! - [`vorbis`] and [`ogg`] for Vorbis, and the Ogg files that it is mostly in
//! - [`voc`], [`vag`], [`svx`], [`smaf`], [`vox`] and [`brstm`] for files of old computers, consoles and phones
//! - [`wavpack`] for WavPack
//! - [`wma`] for Windows Media Audio: Standard, Professional and Lossless, and XMA
//!
//! All decoders give a [`Frame`]: the samples of each channel as `f32` from -1 to 1, and the
//! [`Speaker`]s they are for. The channels are always in the order of WAV files. Samples can be
//! louder than 1, so they have to be limited before they become whole numbers. [`Frame::to_i16`]
//! does that.
//!
//! Sounds with a place in the room, as in Dolby Atmos, are in [`objects`].
//!
//! There are three kinds of types, which work the same way in all modules:
//!
//! - Files, such as [`wav::WavFile`], are read with `new`. They have `sample_rate`, `speakers` and
//!   `frames`. The speakers have the same order as the channels of the frames.
//! - Readers, such as [`ac3::Ac3Reader`], give the packets of files that have nothing around them.
//! - Decoders, such as [`ac3::Decoder`], turn packets into frames with `decode`. If a packet needs the
//!   one before, `reset` forgets it.
//!
//! Damaged data gives a [`DecodeError`], and never a panic. The next packet can be decoded
//! afterwards.

pub mod ac3;
pub mod ac4;
pub mod adpcm;
pub mod adx;
pub mod ahx;
pub mod aiff;
pub mod alac;
pub mod als;
pub mod amr;
pub mod aob;
pub mod ape;
pub mod atrac9;
pub mod au;
pub mod bink;
pub mod brstm;
pub mod caf;
pub mod cook;
pub mod dfpwm;
pub mod dsd;
pub mod dts;
pub mod dv;
pub mod g722;
pub mod g7231;
pub mod g728;
pub mod g729;
pub mod games;
pub mod gsm;
pub mod hca;
pub mod hcom;
pub mod ilbc;
pub mod lc3;
pub mod ldac;
pub mod lpcm;
pub mod mace;
pub mod mp1;
pub mod mp2;
pub mod mp3;
pub mod musepack;
pub mod objects;
pub mod ogg;
pub mod pcm;
pub mod real;
pub mod s302m;
pub mod sbc;
pub mod shorten;
pub mod smacker;
pub mod smaf;
pub mod speex;
pub mod svx;
pub mod truehd;
pub mod tta;
pub mod vag;
pub mod voc;
pub mod vorbis;
pub mod vox;
pub mod wav;
pub mod wavpack;
pub mod wma;

mod asf;
mod bits;
mod chunks;
mod codes;
mod crc;
mod dct;
mod error;
mod frame;
mod g726;
mod labels;
mod low_bits;
mod mp4;
mod tags;

pub use error::DecodeError;
pub use frame::{Frame, Speaker};
