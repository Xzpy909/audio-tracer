//! Reads the sound of a part: the lines of its channels, and how the rest is made from them.

use super::acpl::{self, Kind};
use super::aspx::{self, Envelopes};
use super::spectrum::{self, mix_pair, mix_three, Framing, Mix};
use super::toc::Layout;
use crate::bits::BitReader;
use crate::error::{DecodeError, Result};

/// The places of channels while they are decoded. What they are for depends on the layout.
pub const A: usize = 0;
pub const B: usize = 1;
pub const C: usize = 2;
pub const D: usize = 3;
pub const E: usize = 4;
pub const F: usize = 5;
pub const G: usize = 6;
pub const H: usize = 7;
pub const I: usize = 8;
pub const J: usize = 9;
pub const K: usize = 10;
pub const L: usize = 11;
pub const M: usize = 12;
/// The channel for low frequencies.
pub const LOW: usize = 13;
pub const PLACES: usize = 14;

/// How the channels of a part are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coding {
    /// All are in the packet.
    Simple,
    /// The high bands are made from the low ones.
    Aspx,
    /// Also, some channels are made from others: the lowest bands have both, or there is only one, or
    /// five come from two.
    Acpl1,
    Acpl2,
    Acpl3,
    /// Sums and differences for 11 or 13 channels, without and with made high bands.
    Pairs,
    AspxPairs,
}

/// The loudness of what is quiet was raised.
#[derive(Clone, Debug)]
pub struct Companding {
    pub places: &'static [usize],
    /// All channels share a gain.
    pub is_shared: bool,
    /// For each channel, or only one.
    pub is_on: Vec<bool>,
    /// The others have one gain for the whole time.
    pub has_mean: bool,
    /// The lowest band
    pub start: usize,
}

/// The parameters for coupling.
#[derive(Clone, Debug)]
pub enum Coupling {
    None,
    Pairs(Vec<Pair>),
    Five(Box<Five>),
}

/// For two channels from one.
#[derive(Clone, Debug)]
pub struct Pair {
    pub times: acpl::Times,
    pub alpha: acpl::Values,
    pub beta: acpl::Values,
}

/// For five channels from two.
#[derive(Clone, Debug)]
pub struct Five {
    pub times: acpl::Times,
    /// Alpha and beta for the left and the right side
    pub pairs: [[acpl::Values; 2]; 2],
    pub beta: acpl::Values,
    pub gammas: [acpl::Values; 6],
}

/// What is used when the sound of a packet has passed the first filters.
#[derive(Clone, Debug)]
pub struct Control {
    pub coding: Coding,
    pub companding: Option<Companding>,
    /// The high bands, with the places of their channels.
    pub envelopes: Vec<(usize, Envelopes)>,
    pub coupling: Coupling,
    /// The first band of coupling.
    pub start: usize,
}

/// The lines of a channel, and its blocks.
#[derive(Clone, Debug)]
pub struct Track {
    pub place: usize,
    pub lines: Vec<f32>,
    pub blocks: Vec<usize>,
}

/// Reads the parts of a stream.
#[derive(Clone, Debug)]
pub struct Parser {
    layout: Layout,
    /// The samples of a packet.
    frame: usize,
    is_48: bool,
    config: Option<aspx::Config>,
    coupling: Option<acpl::Config>,
    high: Vec<aspx::Reader>,
    /// The parameters before, for each pair of channels, and for five channels from two.
    pairs: [[[acpl::Before; 2]; 1]; 6],
    five: [[acpl::Before; 2]; 2],
    others: [acpl::Before; 7],
}

/// What is read from one packet.
struct Session<'a, 'b> {
    bits: &'a mut BitReader<'b>,
    frame: usize,
    sequence: u32,
    /// The lines and the framing of each place
    lines: Vec<Vec<f32>>,
    framings: Vec<Option<Framing>>,
}

const MISSING: DecodeError =
    DecodeError::Invalid("an AC-4 packet needs a packet before it that is missing");
const RESERVED: DecodeError = DecodeError::Invalid("an AC-4 packet has a mode that is reserved");

impl Session<'_, '_> {
    /// Reads if the lines are of the kind for speech.
    fn read_kind(&mut self) -> Result<()> {
        match self.bits.flag()? {
            true => Err(DecodeError::Unsupported("the mode for speech of AC-4")),
            false => Ok(()),
        }
    }

    fn framing(&mut self) -> Result<Framing> {
        Framing::read(self.frame, false, false, self.bits)
    }

    fn read_lines(&mut self, place: usize, framing: &Framing) -> Result<()> {
        self.lines[place] = spectrum::read(framing, self.frame, self.sequence, self.bits)?;
        self.framings[place] = Some(framing.clone());
        Ok(())
    }

    fn read_low(&mut self) -> Result<()> {
        let framing = Framing::read_low(self.frame, self.bits)?;
        self.read_lines(LOW, &framing)
    }

    fn read_one(&mut self, place: usize) -> Result<()> {
        self.read_kind()?;
        let framing = self.framing()?;
        self.read_lines(place, &framing)
    }

    /// Reads two channels. Those of a stream with only two can also be speech.
    fn read_two(&mut self, x: usize, y: usize, can_speak: bool) -> Result<()> {
        if self.bits.flag()? {
            let framing = self.framing()?;
            let mix = Mix::read(&framing, self.bits)?;
            self.read_lines(x, &framing)?;
            self.read_lines(y, &framing)?;
            mix_pair(&mix, &mut self.lines, x, y);
        } else {
            let mut framings = Vec::new();
            for _ in 0..2 {
                if can_speak {
                    self.read_kind()?;
                }
                framings.push(self.framing()?);
            }
            self.read_lines(x, &framings[0])?;
            self.read_lines(y, &framings[1])?;
        }
        Ok(())
    }

    /// Reads three to five channels that are mixed.
    fn read_many(&mut self, places: &[usize]) -> Result<()> {
        let framing = self.framing()?;
        let count = places.len();
        let kind = if count == 4 { 0 } else { self.bits.size(4)? };
        let mixes = (0..[2, 4, 5][count - 3]).map(|_| Mix::read(&framing, self.bits));
        let mixes = mixes.collect::<Result<Vec<_>>>()?;
        for &place in places {
            self.read_lines(place, &framing)?;
        }
        let mut all: Vec<_> =
            places.iter().map(|&place| std::mem::take(&mut self.lines[place])).collect();
        if count == 4 {
            for (mix, (x, y)) in mixes.iter().zip([(0, 1), (2, 3), (0, 2), (1, 3)]) {
                mix_pair(mix, &mut all, x, y);
            }
        } else {
            mix_three(kind, &mixes, &mut all)?;
            for (mix, (x, y)) in mixes[2..].iter().zip([(3, 4), (0, 3), (1, 4)]) {
                mix_pair(mix, &mut all, x, y);
            }
        }
        for (&place, lines) in places.iter().zip(all) {
            self.lines[place] = lines;
        }
        Ok(())
    }

    /// Reads the five main channels, in one of four ways. Gives the longest block. In two ways, the one in
    /// the center can come later.
    fn read_five(&mut self) -> Result<(usize, bool)> {
        let has_center = match self.bits.bits(2)? {
            0 => {
                let (x, y) = if self.bits.flag()? { (D, B) } else { (B, D) };
                self.read_two(A, x, false)?;
                self.read_two(y, E, false)?;
                false
            }
            1 => {
                self.read_many(&[A, B, C])?;
                self.read_two(D, E, false)?;
                true
            }
            2 => {
                self.read_many(&[A, B, D, E])?;
                false
            }
            _ => {
                self.read_many(&[A, B, C, D, E])?;
                true
            }
        };
        let framings = [A, B, C, D, E].map(|place| self.framings[place].as_ref());
        let framings: Vec<_> = framings.into_iter().flatten().collect();
        Ok((spectrum::longest(&framings), has_center))
    }

    fn framing_of(&self, place: usize) -> Result<Framing> {
        self.framings[place].clone().ok_or(RESERVED)
    }

    /// Reads how the channels at two places are mixed with others that follow.
    fn read_mixes(&mut self, places: [usize; 2]) -> Result<[Mix; 2]> {
        let (x, y) = (self.framing_of(places[0])?, self.framing_of(places[1])?);
        Ok([Mix::read(&x, self.bits)?, Mix::read(&y, self.bits)?])
    }

    /// Reads two channels that are mixed with two others. Only some of their bands are there.
    fn read_rest(&mut self, longest: usize, from: [usize; 2], to: [usize; 2]) -> Result<()> {
        let count = self.bits.size(spectrum::side_bits(longest))?;
        let framings = [
            self.framing_of(from[0])?.with_share(longest, count),
            self.framing_of(from[1])?.with_share(longest, count),
        ];
        let mixes = [Mix::read(&framings[0], self.bits)?, Mix::read(&framings[1], self.bits)?];
        for (framing, place) in framings.iter().zip(to) {
            self.read_lines(place, framing)?;
        }
        for ((mix, from), to) in mixes.iter().zip(from).zip(to) {
            mix_pair(mix, &mut self.lines, from, to);
        }
        Ok(())
    }
}

impl Parser {
    pub fn new(layout: Layout, frame: usize, is_48: bool) -> Self {
        Parser {
            layout,
            frame,
            is_48,
            config: None,
            coupling: None,
            high: vec![aspx::Reader::default(); PLACES],
            pairs: [[[[0; 15]; 2]; 1]; 6],
            five: [[[0; 15]; 2]; 2],
            others: [[0; 15]; 7],
        }
    }

    /// Reads the settings for the coding.
    fn read_config(&mut self, coding: Coding, bits: &mut BitReader) -> Result<()> {
        self.config = None;
        self.coupling = None;
        if !matches!(coding, Coding::Simple | Coding::Pairs) {
            self.config = Some(aspx::Config::read(bits)?);
        }
        self.coupling = match coding {
            Coding::Acpl1 | Coding::Acpl2 => {
                Some(acpl::Config::read(coding == Coding::Acpl1, bits)?)
            }
            Coding::Acpl3 => Some(acpl::Config::read_five(bits)?),
            _ => None,
        };
        Ok(())
    }

    fn read_companding(
        &self,
        places: &'static [usize],
        coding: Coding,
        bits: &mut BitReader,
    ) -> Result<Companding> {
        let is_shared = places.len() > 1 && bits.flag()?;
        let count = if is_shared { 1 } else { places.len() };
        let is_on = (0..count).map(|_| bits.flag()).collect::<Result<Vec<_>>>()?;
        let has_mean = is_on.contains(&false) && bits.flag()?;
        let start = match &self.coupling {
            Some(config) if coding == Coding::Acpl1 => config.start,
            _ => 0,
        };
        Ok(Companding { places, is_shared, is_on, has_mean, start })
    }

    /// Reads the high bands of some channels, which come alone or in pairs.
    fn read_high(
        &mut self,
        places: &[&[usize]],
        is_start: bool,
        bits: &mut BitReader,
    ) -> Result<Vec<(usize, Envelopes)>> {
        let config = self.config.as_ref().ok_or(MISSING)?;
        let slots = self.frame / 64 / if self.frame >= 1536 { 2 } else { 1 };
        let size = aspx::Size { slots, is_48: self.is_48, is_start };
        let mut all = Vec::new();
        for &places in places {
            let envelopes = self.high[places[0]].read(config, size, places.len(), bits)?;
            all.extend(places.iter().copied().zip(envelopes));
        }
        Ok(all)
    }

    fn read_pairs(&mut self, count: usize, bits: &mut BitReader) -> Result<Coupling> {
        let config = self.coupling.as_ref().ok_or(MISSING)?;
        let mut pairs = Vec::new();
        for before in &mut self.pairs[..count] {
            let times = acpl::Times::read(bits)?;
            let [[alpha, beta]] = acpl::read_pairs(config, &times, before, bits)?;
            pairs.push(Pair { times, alpha, beta });
        }
        Ok(Coupling::Pairs(pairs))
    }

    fn read_five(&mut self, bits: &mut BitReader) -> Result<Coupling> {
        let config = self.coupling.as_ref().ok_or(MISSING)?;
        let times = acpl::Times::read(bits)?;
        let pairs = acpl::read_pairs(config, &times, &mut self.five, bits)?;
        let [before, gammas @ ..] = &mut self.others;
        let beta = acpl::read(Kind::Beta3, config, &times, before, bits)?;
        let mut values: [acpl::Values; 6] = Default::default();
        for (values, before) in values.iter_mut().zip(gammas) {
            *values = acpl::read(Kind::Gamma, config, &times, before, bits)?;
        }
        Ok(Coupling::Five(Box::new(Five { times, pairs, beta, gammas: values })))
    }

    /// Reads the sound of a part. `is_start` means that it needs no packet before.
    pub fn read(
        &mut self,
        sequence: u32,
        is_start: bool,
        bits: &mut BitReader,
    ) -> Result<(Vec<Track>, Control)> {
        let mut session = Session {
            bits,
            frame: self.frame,
            sequence,
            lines: vec![Vec::new(); PLACES],
            framings: vec![None; PLACES],
        };
        let control = match self.layout.mode {
            0 => self.read_mono(is_start, &mut session),
            1 => self.read_stereo(is_start, &mut session),
            2 => self.read_three(is_start, &mut session),
            3 | 4 => self.read_surround(is_start, &mut session),
            5..=10 => self.read_seven(is_start, &mut session),
            _ => self.read_many(is_start, &mut session),
        }?;
        let tracks = session.lines.into_iter().zip(session.framings).enumerate();
        let tracks = tracks.filter_map(|(place, (lines, framing))| {
            Some(Track { place, lines, blocks: framing?.blocks().collect() })
        });
        Ok((tracks.collect(), control))
    }

    fn read_mono(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        let coding = if session.bits.flag()? { Coding::Aspx } else { Coding::Simple };
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        let mut control = Control::new(coding);
        if coding == Coding::Aspx {
            control.companding = Some(self.read_companding(&[A], coding, session.bits)?);
        }
        session.read_one(A)?;
        if coding == Coding::Aspx {
            control.envelopes = self.read_high(&[&[A]], is_start, session.bits)?;
        }
        Ok(control)
    }

    fn read_stereo(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        use Coding::*;
        let coding = [Simple, Aspx, Acpl1, Acpl2][session.bits.size(2)?];
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        let mut control = Control::new(coding);
        match coding {
            Aspx => {
                control.companding = Some(self.read_companding(&[A, B], coding, session.bits)?)
            }
            Acpl1 | Acpl2 => {
                control.companding = Some(self.read_companding(&[A], coding, session.bits)?);
            }
            _ => {}
        }
        match coding {
            Acpl1 if session.bits.flag()? => {
                let first = Framing::read(self.frame, true, false, session.bits)?;
                let second = first.second();
                let mix = Mix::read(&first, session.bits)?;
                session.read_lines(A, &first)?;
                session.read_lines(B, &second)?;
                mix_pair(&mix, &mut session.lines, A, B);
            }
            Acpl1 => {
                session.read_kind()?;
                let first = session.framing()?;
                session.read_kind()?;
                let second = Framing::read(self.frame, false, true, session.bits)?;
                session.read_lines(A, &first)?;
                session.read_lines(B, &second)?;
            }
            Acpl2 => session.read_one(A)?,
            _ => session.read_two(A, B, true)?,
        }
        match coding {
            Aspx => control.envelopes = self.read_high(&[&[A, B]], is_start, session.bits)?,
            Acpl1 | Acpl2 => {
                control.envelopes = self.read_high(&[&[A]], is_start, session.bits)?;
                control.coupling = self.read_pairs(1, session.bits)?;
                control.start = self.coupling.as_ref().map_or(0, |config| config.start);
            }
            _ => {}
        }
        Ok(control)
    }

    fn read_three(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        let coding = if session.bits.flag()? { Coding::Aspx } else { Coding::Simple };
        let mut control = Control::new(coding);
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        if coding == Coding::Aspx {
            control.companding = Some(self.read_companding(&[A, B, C], coding, session.bits)?);
        }
        if session.bits.flag()? {
            session.read_many(&[A, B, C])?;
        } else {
            session.read_two(A, B, true)?;
            session.read_one(C)?;
        }
        if coding == Coding::Aspx {
            control.envelopes = self.read_high(&[&[A, B], &[C]], is_start, session.bits)?;
        }
        Ok(control)
    }

    /// 5.0 and 5.1. D and E are the surround channels.
    fn read_surround(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        use Coding::*;
        let coding = [Simple, Aspx, Acpl1, Acpl2, Acpl3];
        let coding = *coding.get(session.bits.size(3)?).ok_or(RESERVED)?;
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        if self.layout.mode == 4 {
            session.read_low()?;
        }
        let mut control = Control::new(coding);
        control.start = self.coupling.as_ref().map_or(0, |config| config.start);
        let places: &[usize] = match coding {
            Simple => &[],
            Acpl1 | Acpl2 => &[A, B, C],
            Acpl3 => &[A, B],
            _ => &[A, B, C, D, E],
        };
        if !places.is_empty() {
            control.companding = Some(self.read_companding(places, coding, session.bits)?);
        }
        let places: &[&[usize]] = match coding {
            Acpl1 | Acpl2 => {
                let has_center = session.bits.flag()?;
                if has_center {
                    session.read_many(&[A, B, C])?;
                } else {
                    session.read_two(A, B, false)?;
                }
                if coding == Acpl1 {
                    let (x, y) = (session.framing_of(A)?, session.framing_of(B)?);
                    session.read_rest(spectrum::longest(&[&x, &y]), [A, B], [D, E])?;
                }
                if !has_center {
                    session.read_one(C)?;
                }
                &[&[A, B], &[C]]
            }
            Acpl3 => {
                session.read_two(A, B, true)?;
                &[&[A, B]]
            }
            _ => {
                if !session.read_five()?.1 {
                    session.read_one(C)?;
                }
                &[&[A, B], &[D, E], &[C]]
            }
        };
        if coding != Simple {
            control.envelopes = self.read_high(places, is_start, session.bits)?;
        }
        match coding {
            Acpl1 | Acpl2 => control.coupling = self.read_pairs(2, session.bits)?,
            Acpl3 => control.coupling = self.read_five(session.bits)?,
            _ => {}
        }
        Ok(control)
    }

    /// 7.0 and 7.1. What F and G are for depends on the layout.
    fn read_seven(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        use Coding::*;
        let coding = [Simple, Aspx, Acpl1, Acpl2][session.bits.size(2)?];
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        if self.layout.mode.is_multiple_of(2) {
            session.read_low()?;
        }
        let mut control = Control::new(coding);
        control.start = self.coupling.as_ref().map_or(0, |config| config.start);
        if matches!(coding, Acpl1 | Acpl2) {
            let places = &[A, B, C, D, E];
            control.companding = Some(self.read_companding(places, coding, session.bits)?);
        }
        let (longest, has_center) = session.read_five()?;
        // The channels that the other two belong to
        let from = if self.layout.mode <= 6 { [D, E] } else { [A, B] };
        if matches!(coding, Simple | Aspx) {
            session.read_added(from)?;
        } else if coding == Acpl1 {
            session.read_rest(longest, from, [F, G])?;
        }
        if !has_center {
            session.read_one(C)?;
        }
        if coding != Simple {
            // With wide channels in front, these come before the ones at the back.
            let all: &[&[usize]] = match self.layout.mode {
                7 | 8 if coding == Aspx => &[&[A, B], &[F, G], &[C], &[D, E]],
                _ => &[&[A, B], &[D, E], &[C], &[F, G]],
            };
            let count = if coding == Aspx { 4 } else { 3 };
            control.envelopes = self.read_high(&all[..count], is_start, session.bits)?;
        }
        if matches!(coding, Acpl1 | Acpl2) {
            control.coupling = self.read_pairs(2, session.bits)?;
        }
        Ok(control)
    }

    /// 7.0.4, 7.1.4, 9.0.4 and 9.1.4.
    fn read_many(&mut self, is_start: bool, session: &mut Session) -> Result<Control> {
        use Coding::*;
        if session.bits.flag()? {
            return Err(DecodeError::Unsupported("advanced joint channel coding of AC-4"));
        }
        let coding = [Pairs, AspxPairs, Acpl1, Acpl2][session.bits.size(2)?];
        if is_start {
            self.read_config(coding, session.bits)?;
        }
        let has_nine = self.layout.mode >= 13;
        if self.layout.mode.is_multiple_of(2) {
            session.read_low()?;
        }
        let mut control = Control::new(coding);
        control.start = self.coupling.as_ref().map_or(0, |config| config.start);
        if !session.read_five()?.1 {
            session.read_one(C)?;
        }
        session.read_added([D, E])?;
        let places: &[&[usize]] = match coding {
            Pairs => &[],
            AspxPairs if has_nine => &[&[D, H], &[E, I], &[C], &[A, L], &[B, M], &[F, J], &[G, K]],
            AspxPairs => &[&[D, H], &[E, I], &[C], &[A, B], &[F, J], &[G, K]],
            _ => &[&[A, B], &[D, E], &[F, G], &[C]],
        };
        if coding != Pairs {
            control.envelopes = self.read_high(places, is_start, session.bits)?;
        }
        if coding != Acpl2 {
            session.read_two(H, I, false)?;
            session.read_two(J, K, false)?;
            let mut mixes = Vec::new();
            for places in [[H, I], [J, K]] {
                mixes.extend(session.read_mixes(places)?);
            }
            if has_nine {
                session.read_two(L, M, false)?;
                mixes.extend(session.read_mixes([L, M])?);
            }
            let pairs = [(D, H), (E, I), (F, J), (G, K), (A, L), (B, M)];
            for (mix, (from, to)) in mixes.iter().zip(pairs) {
                mix.add(&mut session.lines, from, to);
            }
        }
        if matches!(coding, Acpl1 | Acpl2) {
            let count = if has_nine { 6 } else { 4 };
            control.coupling = self.read_pairs(count, session.bits)?;
        }
        Ok(control)
    }
}

impl Session<'_, '_> {
    /// Reads F and G, which can be mixed with two others.
    fn read_added(&mut self, from: [usize; 2]) -> Result<()> {
        let mixes = match self.bits.flag()? {
            true => Some(self.read_mixes(from)?),
            false => None,
        };
        self.read_two(F, G, false)?;
        for (mix, (from, to)) in mixes.iter().flatten().zip(from.into_iter().zip([F, G])) {
            mix_pair(mix, &mut self.lines, from, to);
        }
        Ok(())
    }
}

impl Control {
    fn new(coding: Coding) -> Self {
        Control {
            coding,
            companding: None,
            envelopes: Vec::new(),
            coupling: Coupling::None,
            start: 0,
        }
    }
}
