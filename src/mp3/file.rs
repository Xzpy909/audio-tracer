//! Whole files.

use super::header::Header;
use super::stream::Stream;
use super::{Decoder, CUT_OFF, MAX_MAIN_DATA_BEGIN};
use crate::error::{DecodeError, Result};
use crate::frame::{Frame, Speaker};
use std::sync::Arc;

/// How many frames before the first one to play must be decoded, so that the result is the same as
/// from the start of the file. In MPEG-2, a frame has just one granule, and two are needed.
const WARM_UP_FRAMES: usize = 2;

/// An `.mp3` file in memory.
///
/// The silence that encoders add at the start and at the end is left out if the file tells how long
/// it is, so that albums play without gaps. Tags are left out too. Frames with another sample rate
/// than the first one are not played. If only some frames have two channels, the others repeat
/// their one channel. What comes before the first frame is skipped, so WAV files with MP3 work too.
#[derive(Clone, Debug)]
pub struct Mp3File<'a> {
    file: &'a [u8],
    stream: Arc<Stream>,
    speakers: Vec<Speaker>,
}

impl<'a> Mp3File<'a> {
    /// Finds all frames of a file. This is quick, as it only looks at the start of each.
    pub fn new(file: &'a [u8]) -> Result<Self> {
        let stream = Stream::find(file).ok_or(DecodeError::Invalid("this file has no MP3"))?;
        let speakers = Speaker::usual(stream.channels);
        Ok(Mp3File { file, stream: Arc::new(stream), speakers })
    }

    /// Samples per second.
    pub fn sample_rate(&self) -> u32 {
        self.stream.header.sample_rate()
    }

    /// The speakers in the order in which the frames have them.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// The exact number of samples in each channel.
    pub fn len(&self) -> u64 {
        self.stream.samples
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.stream.samples == 0
    }

    /// The average number of bits per second.
    pub fn bit_rate(&self) -> u32 {
        let frames = &self.stream.frames;
        let bytes: u64 = frames.iter().map(|frame| frame.length as u64).sum();
        let samples = frames.len() * self.stream.header.samples_per_frame();
        (bytes * 8 * u64::from(self.sample_rate()) / samples.max(1) as u64) as u32
    }

    /// Decodes the file. A frame has up to 1152 samples.
    ///
    /// A damaged part gives an error, and then it goes on. What can't be decoded of a frame is
    /// silent, so that the frames always have [`len`](Self::len) samples together.
    pub fn frames(&self) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        self.frames_from(0)
    }

    /// Like [`frames`](Self::frames), from a sample on. It is counted for one channel. The sound is
    /// exactly the same as after decoding everything before it.
    pub fn frames_from(&self, sample: u64) -> impl Iterator<Item = Result<Frame>> + use<'a> {
        let stream = Arc::clone(&self.stream);
        let position = stream.skip + sample.min(stream.samples);
        let next = (position / stream.header.samples_per_frame() as u64) as usize;
        let mut frames = Frames {
            file: self.file,
            speakers: self.speakers.clone(),
            decoder: Decoder::new(),
            next,
            position,
            end: stream.skip + stream.samples,
            is_cut_off: stream.is_cut_off,
            ready: None,
            stream,
        };
        if position < frames.end {
            frames.prepare();
        }
        frames
    }
}

struct Frames<'a> {
    file: &'a [u8],
    stream: Arc<Stream>,
    speakers: Vec<Speaker>,
    decoder: Decoder,
    /// The next frame of the file.
    next: usize,
    /// How many samples there were, with those that are left out at the start.
    position: u64,
    end: u64,
    /// Whether there is still an error to give at the end.
    is_cut_off: bool,
    /// A frame that comes after its error.
    ready: Option<Frame>,
}

impl<'a> Frames<'a> {
    /// Brings the decoder into the state that it has before the next frame.
    fn prepare(&mut self) {
        let first_decoded = self.next.saturating_sub(WARM_UP_FRAMES);
        // The first frame to decode can need data from several frames before it.
        let mut first_fed = first_decoded;
        let mut available = 0;
        while first_fed > 0 && available < MAX_MAIN_DATA_BEGIN {
            first_fed -= 1;
            let (header, data) = self.frame(first_fed);
            available += data.len().saturating_sub(header.main_data_offset());
        }
        // Errors here are about sound before the place to start.
        for i in first_fed..first_decoded {
            let _ = self.check_gap(i);
            let (header, data) = self.frame(i);
            self.decoder.feed(&header, data);
        }
        for i in first_decoded..self.next {
            let _ = self.decode(i);
        }
    }

    fn frame(&self, i: usize) -> (Header, &'a [u8]) {
        let data = self.stream.frames[i].of(self.file);
        (Header::parse(data).expect("it was read before"), data)
    }

    fn decode(&mut self, i: usize) -> (Frame, Result<()>) {
        let gap = self.check_gap(i);
        let (header, data) = self.frame(i);
        let (mut frame, result) = self.decoder.decode_frame(&header, data);
        if frame.channels().len() < self.speakers.len() {
            let channel = &frame.channels()[0];
            let channels = vec![channel.clone(); self.speakers.len()];
            frame = Frame::new(frame.sample_rate(), &self.speakers, channels);
        }
        (frame, gap.and(result))
    }

    /// If a frame doesn't come right after the one before, a damaged one is probably missing. What
    /// the next frames need from it must not be taken from older ones.
    fn check_gap(&mut self, i: usize) -> Result<()> {
        let frames = &self.stream.frames;
        if i > 0 && frames[i - 1].end() != frames[i].start {
            self.decoder.forget_main_data();
            if frames[i].follows_damage {
                return Err(DecodeError::Invalid("a part of an MP3 file is damaged"));
            }
        }
        Ok(())
    }
}

impl Iterator for Frames<'_> {
    type Item = Result<Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(frame) = self.ready.take() {
            return Some(Ok(frame));
        }
        if self.position >= self.end {
            return std::mem::take(&mut self.is_cut_off).then_some(Err(CUT_OFF));
        }
        let (mut frame, result) = self.decode(self.next);
        let start = self.next as u64 * frame.len() as u64;
        frame.trim((self.position - start) as usize, (self.end - start) as usize);
        self.next += 1;
        self.position += frame.len() as u64;
        if let Err(error) = result {
            self.ready = Some(frame);
            return Some(Err(error));
        }
        Some(Ok(frame))
    }
}
