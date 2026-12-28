//! Decodes a file and writes a WAV file with floating point samples.
//!
//! Usage: `decode INPUT [OUTPUT]`. Without an output, it only shows what is in the file.

use audio_tracer::{ac3, dts, mp2, truehd, vorbis, wav, DecodeError, Frame};
use std::error::Error;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args().skip(1);
    let input = arguments.next().ok_or("usage: decode INPUT [OUTPUT]")?;
    let file = std::fs::read(input)?;

    let mut output = Output::default();
    let start = Instant::now();
    match &file[..file.len().min(8)] {
        [b'O', b'g', b'g', b'S', ..] => {
            vorbis::OggFile::new(&file)?.for_each(|frame| output.add(frame))
        }
        [0x0b, 0x77, ..] => {
            let mut decoder = ac3::Decoder::new();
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
            for packet in dts::DtsReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        // For the layers I and III, the bits after the first 13 are others.
        [0xff, 0xf4 | 0xf5 | 0xfc | 0xfd, ..] => {
            let mut decoder = mp2::Decoder::new();
            for packet in mp2::Mp2Reader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        [_, _, _, _, 0xf8, 0x72, 0x6f, 0xba | 0xbb] => {
            let mut decoder = truehd::Decoder::new();
            for packet in truehd::TrueHdReader::new(&file) {
                output.add(packet.and_then(|packet| decoder.decode(packet)));
            }
        }
        _ => {
            let wav = wav::WavFile::new(&file)?;
            let decoder = wav.decoder()?;
            let parts = wav.data().chunks(4096 * decoder.block());
            parts.for_each(|part| output.add(Ok(decoder.decode(part))));
        }
    }
    let time = start.elapsed();

    output.show(time);
    if let Some(path) = arguments.next() {
        std::fs::write(path, output.wav())?;
    }
    Ok(())
}

#[derive(Default)]
struct Output {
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
