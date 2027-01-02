//! Decodes a file and writes a WAV file with floating point samples.
//!
//! Usage: `decode INPUT [OUTPUT] [--room]`. Without an output, it only shows what is in the file. With
//! `--room`, the objects of Dolby Atmos and the height channels of DTS:X are played for 7.1 speakers
//! and four above.

use audio_tracer::objects::Renderer;
use audio_tracer::Speaker::*;
use audio_tracer::{
    ac3, ac4, adx, ahx, aiff, als, amr, aob, ape, au, bink, brstm, caf, dfpwm, dsd, dts, dv, g722,
    g729, games, gsm, hca, hcom, ilbc, lc3, ldac, mp1, mp2, mp3, musepack, real, sbc, shorten,
    smacker, smaf, speex, svx, truehd, tta, vag, voc, vorbis, vox, wav, wavpack, wma, DecodeError,
    Frame,
};
use std::error::Error;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let (options, arguments): (Vec<_>, Vec<_>) =
        std::env::args().skip(1).partition(|argument| argument == "--room");
    let has_room = !options.is_empty();
    let mut arguments = arguments.into_iter();
    let input = arguments.next().ok_or("usage: decode INPUT [OUTPUT] [--room]")?;
    let file = std::fs::read(&input)?;

    // Some files start with tags for the title and the like.
    let sound = file.get(tag_size(&file)..).unwrap_or(&[]);

    let mut output = Output::default();
    if has_room {
        output.renderer = Some(Renderer::new(&[
            FrontLeft,
            FrontRight,
            FrontCenter,
            LowFrequency,
            BackLeft,
            BackRight,
            SideLeft,
            SideRight,
            TopFrontLeft,
            TopFrontRight,
            TopBackLeft,
            TopBackRight,
        ]));
    }
    let start = Instant::now();
    match &sound[..sound.len().min(8)] {
        // Nothing in such a file tells what it is.
        _ if input.ends_with(".g722") => {
            g722::G722File::new(&file).frames().for_each(|frame| output.add(frame))
        }
        _ if input.ends_with(".dfpwm") => {
            dfpwm::DfpwmFile::new(&file).frames().for_each(|frame| output.add(frame))
        }
        // Old ones have no sign at their start.
        _ if [".mpc", ".mp+", ".mpp"].iter().any(|end| input.ends_with(end)) => {
            musepack::MpcFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        _ if input.ends_with(".g729") => {
            g729::G729File::new(&file).frames().for_each(|frame| output.add(frame))
        }
        _ if input.ends_with(".vox") => {
            vox::VoxFile::new(&file, 8000)?.frames().for_each(|frame| output.add(frame))
        }
        _ if input.ends_with(".gsm") => {
            gsm::GsmFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'O', b'g', b'g', b'S', ..] if speex::SpeexFile::new(&file).is_ok() => {
            speex::SpeexFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'O', b'g', b'g', b'S', ..] => {
            vorbis::OggFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'#', b'!', b'i', b'L', b'B', b'C', ..] => {
            ilbc::IlbcFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'#', b'!', b'A', b'M', b'R', ..] => {
            let reader = amr::AmrReader::new(&file)?;
            let mut decoder = amr::Decoder::new(reader.band());
            reader.for_each(|packet| output.add(packet.and_then(|packet| decoder.decode(packet))));
        }
        [0x1c, 0xcc, ..] => lc3::Lc3File::new(&file)?.frames().for_each(|frame| output.add(frame)),
        [0xac, 0x40 | 0x41, ..] => {
            ac4::Ac4File::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [_, _, _, _, b'f', b't', b'y', b'p'] if ac4::Ac4File::new(&file).is_ok() => {
            ac4::Ac4File::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [0x0b, 0x77, ..] => {
            let mut decoder = ac3::Decoder::new();
            decoder.set_objects(has_room);
            for packet in ac3::Ac3Reader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [0x7f, 0xfe, ..]
        | [0xfe, 0x7f, ..]
        | [0x1f, 0xff, ..]
        | [0xff, 0x1f, ..]
        | [0x64, 0x58, ..]
        | b"DTSHDHDR" => {
            let mut decoder = dts::Decoder::new();
            decoder.set_heights(has_room);
            for packet in dts::DtsReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        // The two bits after the first 13 tell the layer.
        [0xff, 0xf6 | 0xf7 | 0xfe | 0xff, ..] => {
            let mut decoder = mp1::Decoder::new();
            for packet in mp1::Mp1Reader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [0xff, 0xf4 | 0xf5 | 0xfc | 0xfd, ..] => {
            let mut decoder = mp2::Decoder::new();
            for packet in mp2::Mp2Reader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [0xff, 0xe2 | 0xe3 | 0xf2 | 0xf3 | 0xfa | 0xfb, ..] => {
            mp3::Mp3File::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [_, _, _, _, 0xf8, 0x72, 0x6f, 0xba | 0xbb] => {
            let mut decoder = truehd::Decoder::new();
            decoder.set_objects(has_room);
            for packet in truehd::TrueHdReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [b'M', b'A', b'C', b' ' | b'F', ..] => {
            ape::ApeFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'.', b'R', b'M', b'F', ..] | [b'.', b'r', b'a', 0xfd, ..] => {
            real::RealFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'A', b'L', b'S', 0, ..] | [_, _, _, _, b'f', b't', b'y', b'p'] => {
            als::AlsFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'T', b'T', b'A', ..] => {
            tta::TtaFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'w', b'v', b'p', b'k', ..] => {
            let mut decoder = wavpack::Decoder::new();
            for packet in wavpack::WavPackReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        _ if games::Kind::find(&file).is_some() => {
            games::GameFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        b"Creative" => voc::VocFile::new(&file)?.frames().for_each(|frame| output.add(frame)),
        [0, 0, 1, 0xba, ..] => {
            aob::AobFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'V', b'A', b'G', b'p', ..] => {
            vag::VagFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'M', b'M', b'M', b'D', ..] => {
            smaf::SmafFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'R' | b'C' | b'F', b'S', b'T', b'M', ..] => {
            brstm::BrstmFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'F', b'O', b'R', b'M', ..] if svx::SvxFile::new(&file).is_ok() => {
            svx::SvxFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'F', b'O', b'R', b'M', ..] => {
            aiff::AiffFile::new(&file)?.frames().for_each(|frame| output.add(frame));
        }
        [b'.', b's', b'n', b'd', ..] | [b'd', b'n', b's', b'.', ..] => {
            au::AuFile::new(&file)?.frames().for_each(|frame| output.add(frame));
        }
        [b'c', b'a', b'f', b'f', ..] => {
            caf::CafFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'D', b'S', b'D', b' ', ..] | [b'F', b'R', b'M', b'8', ..] => {
            dsd::DsdFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'B', b'I', b'K', ..] | [b'K', b'B', b'2', ..] => {
            bink::BinkFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'a', b'j', b'k', b'g', ..] => {
            shorten::ShortenFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'S', b'M', b'K', ..] => {
            smacker::SmackerFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [0x9c, ..] | [0xad, 0, 0, ..] => {
            let mut decoder = sbc::Decoder::new();
            for packet in sbc::SbcReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [0x1f, 7, 0, _, ..] => {
            for decoder in [dv::Decoder::new(), dv::Decoder::for_second_sound()] {
                let has_sound = |frame: &[u8]| decoder.decode(frame).is_ok();
                if dv::DvReader::new(&file).flatten().next().is_some_and(has_sound) {
                    for packet in dv::DvReader::new(&file) {
                        output.add(packet.and_then(|packet| decoder.decode(packet)));
                    }
                }
            }
        }
        [0xaa, 0..=0x77, ..] => {
            let mut decoder = ldac::Decoder::new();
            for packet in ldac::LdacReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [b'H' | 0xc8, b'C' | 0xc3, b'A' | 0xc1, 0 | 0x80, ..] => {
            hca::HcaFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [0x80, 0, _, _, 0x10 | 0x11, ..] => {
            ahx::AhxFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [0x80, 0, ..] => adx::AdxFile::new(&file)?.frames().for_each(|frame| output.add(frame)),
        [0x30, 0x26, 0xb2, 0x75, ..] => {
            wma::WmaFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        _ if hcom::HcomFile::new(&file).is_ok() => {
            hcom::HcomFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        _ if input.ends_with(".xma") || input.ends_with(".xwma") => {
            wma::XmaFile::new(&file)?.frames().for_each(|frame| output.add(frame))
        }
        [b'R', b'I', b'F', b'F', ..] if wavpack::OldWavPackFile::new(&file).is_ok() => {
            let file = wavpack::OldWavPackFile::new(&file)?;
            file.frames().for_each(|frame| output.add(frame))
        }
        _ => wav::WavFile::new(&file)?.frames().for_each(|frame| output.add(frame)),
    }
    let time = start.elapsed();

    output.show(time);
    if let Some(path) = arguments.next() {
        std::fs::write(path, output.wav())?;
    }
    Ok(())
}

/// The size of an ID3v2 tag, which the decoders skip on their own.
fn tag_size(file: &[u8]) -> usize {
    match file {
        [b'I', b'D', b'3', _, _, _, a, b, c, d, ..] => {
            10 + [a, b, c, d].iter().fold(0, |size, byte| size << 7 | usize::from(**byte))
        }
        _ => 0,
    }
}

#[derive(Default)]
struct Output {
    renderer: Option<Renderer>,
    /// The first frame with sound.
    first: Option<Frame>,
    samples: Vec<f32>,
    /// How many frames were left out because they are not like the first one.
    others: usize,
    errors: Vec<DecodeError>,
}

impl Output {
    fn add(&mut self, frame: Result<Frame, DecodeError>) {
        match frame {
            Ok(frame) if frame.is_empty() => {}
            Ok(frame) => {
                let frame = match &mut self.renderer {
                    Some(renderer) => renderer.render(&frame),
                    None => frame,
                };
                let first = self.first.get_or_insert_with(|| frame.clone());
                if (first.sample_rate(), first.speakers())
                    == (frame.sample_rate(), frame.speakers())
                {
                    self.samples.extend(frame.to_interleaved());
                } else {
                    self.others += 1;
                }
            }
            Err(error) => self.errors.push(error),
        }
    }

    fn show(&self, time: Duration) {
        if let Some(first) = &self.first {
            let seconds = self.samples.len() as f64
                / first.speakers().len() as f64
                / f64::from(first.sample_rate());
            println!("{} Hz, {:?}", first.sample_rate(), first.speakers());
            println!("{seconds:.3} seconds of sound, decoded in {time:.3?}");
        }
        if self.others > 0 {
            println!("{} frames with other channels or another rate were left out", self.others);
        }
        if let Some(error) = self.errors.first() {
            println!("{} errors, the first is: {error}", self.errors.len());
        }
    }

    fn wav(&self) -> Vec<u8> {
        let (rate, channels) = match &self.first {
            Some(first) => (first.sample_rate(), first.speakers().len() as u32),
            None => (48000, 1),
        };
        let size = 4 * self.samples.len() as u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + size).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x03\0");
        wav.extend((channels as u16).to_le_bytes());
        wav.extend(rate.to_le_bytes());
        wav.extend((4 * channels * rate).to_le_bytes());
        wav.extend((4 * channels as u16).to_le_bytes());
        wav.extend(b"\x20\0data");
        wav.extend(size.to_le_bytes());
        wav.extend(self.samples.iter().flat_map(|sample| sample.to_le_bytes()));
        wav
    }
}
