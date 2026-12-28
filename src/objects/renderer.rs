//! Turns objects into channels for speakers.
//!
//! It works as in ETSI TS 103 448, and comes from the source code of SpatialAudioBridge, see NOTICE.

use super::{Place, Zone};
use crate::frame::{Frame, Speaker};

/// Turns the objects of frames into channels for the speakers there are.
///
/// An object is played by the speakers around its place, so that it is as loud everywhere. Channels
/// for speakers that are not there go to those near them.
///
/// It follows a public standard for this metadata, ETSI TS 103 448. Devices with a decoder of Dolby
/// or DTS can sound a bit different. Settings for the loudness of objects in rooms with few speakers
/// are not used, only the usual values of the standard.
///
/// The result can be louder than 1, as many sounds can come from one speaker.
///
/// ```no_run
/// use audio_tracer::objects::Renderer;
/// use audio_tracer::truehd::{Decoder, TrueHdReader};
/// use audio_tracer::Speaker::*;
///
/// let file = std::fs::read("moonforge.thd")?;
/// let mut decoder = Decoder::new();
/// decoder.set_objects(true);
/// let mut renderer = Renderer::new(&[
///     FrontLeft, FrontRight, FrontCenter, LowFrequency, BackLeft, BackRight, SideLeft, SideRight,
///     TopFrontLeft, TopFrontRight, TopBackLeft, TopBackRight,
/// ]);
/// for packet in TrueHdReader::new(&file) {
///     let frame = renderer.render(&decoder.decode(packet?)?);
///     println!("{} samples for {:?}", frame.len(), frame.speakers());
/// }
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone, Debug)]
pub struct Renderer {
    speakers: Vec<Speaker>,
    /// All speakers but those for low frequencies.
    targets: Vec<Target>,
    objects: Vec<Route>,
}

/// A speaker that can play objects.
#[derive(Clone, Copy, Debug)]
struct Target {
    /// Its number in the list of speakers.
    channel: usize,
    /// Its place, in the same way as [`Place::position`].
    position: [f32; 3],
    group: Group,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Front,
    Center,
    Wide,
    Side,
    Back,
    Above,
}

/// How loud each speaker plays an object.
#[derive(Clone, Debug)]
struct Route {
    place: Option<Place>,
    gains: Vec<f32>,
    goal: Vec<f32>,
    /// How many samples are left until the gains are those of the goal.
    left: usize,
}

impl Renderer {
    /// Makes a renderer for these speakers. The channels it gives are in the order of
    /// [`Speaker`], as always. It has no sound for [`Speaker::Unknown`].
    pub fn new(speakers: &[Speaker]) -> Self {
        let mut speakers = Speaker::sorted(speakers);
        speakers.dedup();
        let has = |speaker| speakers.contains(&speaker);
        // With only two speakers behind the front ones, they are for all that is there.
        let has_both = [Speaker::SideLeft, Speaker::SideRight].into_iter().any(has)
            && [Speaker::BackLeft, Speaker::BackRight].into_iter().any(has);
        let targets = speakers.iter().enumerate().filter_map(|(channel, &speaker)| {
            let (mut position, group) = place_of(speaker)?;
            if group == Group::Side && !has_both {
                position[1] = -1.0;
            }
            Some(Target { channel, position, group })
        });
        let targets = targets.collect();
        Renderer { speakers, targets, objects: Vec::new() }
    }

    /// The speakers in the order of the channels it gives.
    pub fn speakers(&self) -> &[Speaker] {
        &self.speakers
    }

    /// Forgets where the objects are. Use this together with `reset` of the decoder.
    pub fn reset(&mut self) {
        self.objects.clear();
    }

    /// Gives a frame with only channels. The frames have to come in the order of the stream.
    pub fn render(&mut self, frame: &Frame) -> Frame {
        let length = frame.len();
        let mut output = vec![vec![0.0; length]; self.speakers.len()];
        for (&speaker, samples) in frame.speakers().iter().zip(frame.channels()) {
            for (output, gain) in output.iter_mut().zip(self.gains_for_speaker(speaker)) {
                add(output, samples, gain);
            }
        }

        if self.objects.len() != frame.objects().len() {
            let silence = vec![0.0; self.speakers.len()];
            let route = Route { place: None, gains: silence.clone(), goal: silence, left: 0 };
            self.objects = vec![route; frame.objects().len()];
        }
        for (i, object) in frame.objects().iter().enumerate() {
            let mut start = 0;
            for step in object.moves() {
                let at = step.start.min(length);
                self.objects[i].play(&object.samples()[start..at], &mut output, start);
                start = at;
                let route = &self.objects[i];
                let goal = if route.place == Some(step.place) {
                    None
                } else {
                    Some(self.gains_for_place(&step.place))
                };
                let route = &mut self.objects[i];
                route.goal = goal.unwrap_or_else(|| std::mem::take(&mut route.goal));
                route.place = Some(step.place);
                route.left = step.duration.saturating_add(1);
            }
            self.objects[i].play(&object.samples()[start..], &mut output, start);
        }
        Frame::new(frame.sample_rate(), &self.speakers, output)
    }

    /// How loud each speaker plays a channel for this speaker.
    fn gains_for_speaker(&self, speaker: Speaker) -> Vec<f32> {
        use Speaker::*;
        // The speaker itself, or the one that is used instead of it
        let other = match speaker {
            LowFrequency2 => LowFrequency,
            SideLeft => BackLeft,
            SideRight => BackRight,
            BackLeft => SideLeft,
            BackRight => SideRight,
            _ => speaker,
        };
        for speaker in [speaker, other] {
            if let Some(i) = self.speakers.iter().position(|&s| s == speaker) {
                let mut gains = vec![0.0; self.speakers.len()];
                gains[i] = 1.0;
                return gains;
            }
        }
        match place_of(speaker) {
            Some((position, _)) => self.spread(&self.targets, &point(&self.targets, position)),
            None => vec![0.0; self.speakers.len()],
        }
    }

    /// How loud each speaker plays an object at this place.
    fn gains_for_place(&self, place: &Place) -> Vec<f32> {
        let mut place = *place;
        if !place.can_be_above {
            place.position[2] = 0.0;
        }
        let can_play = |group| {
            use Group::*;
            (group != Above || place.can_be_above)
                && match place.zone {
                    Zone::All => true,
                    Zone::NoBack => group != Back,
                    Zone::NoSides => !matches!(group, Side | Wide),
                    Zone::CenterAndBack => !matches!(group, Front | Wide | Side),
                    Zone::Front => !matches!(group, Side | Wide | Back),
                    Zone::NoFront => !matches!(group, Front | Center | Wide),
                }
        };
        let targets: Vec<Target> =
            self.targets.iter().copied().filter(|target| can_play(target.group)).collect();
        // If no speaker is left, it would be silent.
        let targets = if targets.is_empty() { &self.targets } else { &targets };

        if place.snap {
            let distance = |position: [f32; 3]| {
                let square = |i: usize| (position[i] - place.position[i]).powi(2);
                square(0) / 16.0 + 4.0 * square(1) + 4.0 * 32.0 * square(2)
            };
            let nearest = SNAP
                .iter()
                .filter_map(|&speaker| place_of(speaker))
                .filter(|&(_, group)| can_play(group))
                .min_by(|a, b| distance(a.0).total_cmp(&distance(b.0)));
            if let Some((position, _)) = nearest {
                place.position = position;
            }
            place.size = [0.0; 3];
            place.split = 0.0;
        }

        let gains = if place.split > 0.0 {
            split(targets, &place)
        } else if place.size.iter().any(|&size| size > 0.0) {
            large(targets, &place)
        } else {
            point(targets, place.position)
        };
        let gain = place.gain * loudness(targets, place.position);
        let gains: Vec<f32> = gains.iter().map(|value| value * gain).collect();
        self.spread(targets, &gains)
    }

    /// Turns the gains for some targets into those for all speakers.
    fn spread(&self, targets: &[Target], gains: &[f32]) -> Vec<f32> {
        let mut all = vec![0.0; self.speakers.len()];
        for (target, &gain) in targets.iter().zip(gains) {
            all[target.channel] = gain;
        }
        all
    }
}

impl Route {
    /// Adds some samples to the output, from `start` on.
    fn play(&mut self, samples: &[f32], output: &mut [Vec<f32>], start: usize) {
        let moving = self.left.min(samples.len());
        let share = 1.0 / self.left.max(1) as f32;
        let (first, rest) = samples.split_at(moving);
        for ((output, gain), &goal) in output.iter_mut().zip(&mut self.gains).zip(&self.goal) {
            let output = &mut output[start..start + samples.len()];
            let step = (goal - *gain) * share;
            if moving > 0 && (step != 0.0 || *gain != 0.0) {
                for (i, (output, sample)) in output.iter_mut().zip(first).enumerate() {
                    *output += sample * (*gain + step * (i + 1) as f32);
                }
            }
            *gain = if moving == self.left { goal } else { *gain + step * moving as f32 };
            add(&mut output[moving..], rest, *gain);
        }
        self.left -= moving;
    }
}

fn add(output: &mut [f32], samples: &[f32], gain: f32) {
    if gain != 0.0 {
        output.iter_mut().zip(samples).for_each(|(output, sample)| *output += sample * gain);
    }
}

/// Where a speaker is, unless it is for low frequencies or not known.
fn place_of(speaker: Speaker) -> Option<([f32; 3], Group)> {
    use Speaker::*;
    Some(match speaker {
        FrontLeft => ([-1.0, 1.0, 0.0], Group::Front),
        FrontRight => ([1.0, 1.0, 0.0], Group::Front),
        FrontCenter => ([0.0, 1.0, 0.0], Group::Center),
        FrontLeftOfCenter => ([-0.5, 1.0, 0.0], Group::Front),
        FrontRightOfCenter => ([0.5, 1.0, 0.0], Group::Front),
        WideLeft => ([-1.0, 0.4142, 0.0], Group::Wide),
        WideRight => ([1.0, 0.4142, 0.0], Group::Wide),
        SideLeft => ([-1.0, 0.0, 0.0], Group::Side),
        SideRight => ([1.0, 0.0, 0.0], Group::Side),
        BackLeft => ([-1.0, -1.0, 0.0], Group::Back),
        BackRight => ([1.0, -1.0, 0.0], Group::Back),
        BackCenter => ([0.0, -1.0, 0.0], Group::Back),
        TopFrontLeft => ([-0.5, 0.5, 1.0], Group::Above),
        TopFrontCenter => ([0.0, 0.5, 1.0], Group::Above),
        TopFrontRight => ([0.5, 0.5, 1.0], Group::Above),
        TopSideLeft => ([-0.5, 0.0, 1.0], Group::Above),
        TopCenter => ([0.0, 0.0, 1.0], Group::Above),
        TopSideRight => ([0.5, 0.0, 1.0], Group::Above),
        TopBackLeft => ([-0.5, -0.5, 1.0], Group::Above),
        TopBackCenter => ([0.0, -0.5, 1.0], Group::Above),
        TopBackRight => ([0.5, -0.5, 1.0], Group::Above),
        LowFrequency | LowFrequency2 | Unknown => return None,
    })
}

/// The places to which objects can snap. If two are as near, the first one counts.
const SNAP: [Speaker; 19] = {
    use Speaker::*;
    [
        FrontCenter,
        TopBackLeft,
        TopBackCenter,
        TopBackRight,
        TopSideLeft,
        TopCenter,
        TopSideRight,
        TopFrontLeft,
        TopFrontCenter,
        TopFrontRight,
        BackLeft,
        BackCenter,
        BackRight,
        SideLeft,
        SideRight,
        WideLeft,
        WideRight,
        FrontLeft,
        FrontRight,
    ]
};

/// How much less loud an object is if there are few speakers behind or above the listener.
fn loudness(targets: &[Target], [_, y, z]: [f32; 3]) -> f32 {
    let share = |groups: &[Group]| {
        let count = targets.iter().filter(|target| groups.contains(&target.group)).count();
        (count as f32 / 4.0).min(1.0)
    };
    let around = share(&[Group::Wide, Group::Side, Group::Back]);
    let most = (-4.5 + 3.0 * around + 1.5 * share(&[Group::Above])).min(0.0);
    let depth = ((1.0 - y) / 1.2).clamp(0.0, 1.0);
    let height = ((z.abs() - 0.2) / 0.8).clamp(0.0, 1.0);
    10f32.powf(most * (depth + height).min(1.0) / 20.0)
}

/// How loud each target is for one of the three directions: only the two around the position are, and
/// their squares add up to 1. Only targets that are the same in the directions after it are compared:
/// first comes the height, then the depth, and then the width.
fn pan(targets: &[Target], direction: usize, position: f32) -> impl Iterator<Item = f32> + '_ {
    targets.iter().map(move |target| {
        let this = target.position[direction];
        let row = targets.iter().filter(|other| {
            (direction + 1..3).all(|i| (other.position[i] - target.position[i]).abs() < 0.001)
        });
        let others = row.map(|other| other.position[direction]);
        let other = if this >= position {
            others.filter(|&other| other < this).reduce(f32::max)
        } else {
            others.filter(|&other| other > this).reduce(f32::min)
        };
        let Some(other) = other else { return 1.0 };
        // Another one is nearer on the same side.
        if (this > position && other > position) || (this < position && other < position) {
            return 0.0;
        }
        let distance = (this - position) / (this - other);
        (distance * std::f32::consts::FRAC_PI_2).cos().max(0.0)
    })
}

/// How loud each target is for a point.
fn point(targets: &[Target], [x, y, z]: [f32; 3]) -> Vec<f32> {
    let gains = pan(targets, 0, x).zip(pan(targets, 1, y)).zip(pan(targets, 2, z));
    gains.map(|((x, y), z)| x * y * z).collect()
}

/// Two points at the same distance from the place.
fn split(targets: &[Target], place: &Place) -> Vec<f32> {
    let [x, y, z] = place.position;
    // Both have to be in the room.
    let distance = place.split.min(1.0 - x.abs());
    let left = point(targets, [x - distance, y, z]);
    let right = point(targets, [x + distance, y, z]);
    same_loudness(left.iter().zip(&right).map(|(&a, &b)| f64::from(a + b)).collect())
        .iter()
        .map(|&gain| gain as f32)
        .collect()
}

/// Makes the sum of the squares 1.
fn same_loudness(mut gains: Vec<f64>) -> Vec<f64> {
    let total = gains.iter().map(|gain| gain * gain).sum::<f64>().sqrt().max(1e-5);
    gains.iter_mut().for_each(|gain| *gain /= total);
    gains
}

/// How loud each target is for an object with a size. It is the sum of many points inside of the room
/// and at the walls, which are louder near the object.
fn large(targets: &[Target], place: &Place) -> Vec<f32> {
    /// How many points there are in each direction.
    const POINTS: [usize; 3] = [20, 20, 8];
    // The numbers in the standard are for places from 0 to 1.
    let [x, y, z] = place.position.map(f64::from);
    let position = [(x + 1.0) / 2.0, (1.0 - y) / 2.0, z.max(0.0)];
    let to_place = |i: usize, value: f64| {
        (match i {
            0 => 2.0 * value - 1.0,
            1 => 1.0 - 2.0 * value,
            _ => value,
        }) as f32
    };
    let size = place.size.map(|size| match f64::from(size) {
        size if size < 1e-5 => 0.0,
        size if size <= 0.2 => 1.5 * size,
        size if size <= 0.5 => 7.0 / 3.0 * size - 1.0 / 6.0,
        size if size <= 0.75 => 3.2 * size - 0.6,
        size => 4.0 * size - 1.2,
    });
    let reach: [f64; 3] = std::array::from_fn(|i| size[i].max(2.0 / (POINTS[i] - 1) as f64));
    let mut sorted = size;
    sorted.sort_by(|a, b| b.total_cmp(a));
    let whole = (6.0 * sorted[0] + 2.0 * sorted[1] + sorted[2]) / 9.0;
    let power = 6.0 - (whole - 0.5).max(0.0) * 4.0 / 2.3;

    let weight = |i: usize, at: f64| 10f64.powf(-(1.5 * (at - position[i]) / reach[i]).powi(4));
    // The sums for each direction, and only those of the two walls
    let sum = |i: usize, points: &mut dyn Iterator<Item = f64>| {
        let mut sums = vec![0.0; targets.len()];
        for at in points {
            let weight = weight(i, at);
            for (sum, gain) in sums.iter_mut().zip(pan(targets, i, to_place(i, at))) {
                *sum += (f64::from(gain) * weight).powf(power);
            }
        }
        sums
    };
    let all: [Vec<f64>; 3] = std::array::from_fn(|i| {
        let last = POINTS[i] - 1;
        sum(i, &mut (0..=last).map(|point| point as f64 / last as f64))
    });
    let walls: [Vec<f64>; 3] = std::array::from_fn(|i| sum(i, &mut [0.0, 1.0].into_iter()));

    let inside = (0..targets.len()).map(|j| (all[0][j] * all[1][j] * all[2][j]).powf(1.0 / power));
    let inside = same_loudness(inside.collect());
    let at_walls = (0..targets.len()).map(|j| {
        let share = |i: usize| walls[i][j] * all[(i + 1) % 3][j] * all[(i + 2) % 3][j];
        share(0) + share(1) + share(2)
    });
    let at_walls = same_loudness(at_walls.collect());
    // Near a wall, the points inside are less loud.
    let inner: f64 = (0..3)
        .map(|i| {
            let distance = position[i].min(1.0 - position[i]);
            (distance / reach[i].max(0.2)).min(1.0)
        })
        .product();
    let gains = at_walls.iter().zip(&inside).map(|(a, b)| (a + inner * b).powf(1.0 / power));
    let gains = same_loudness(gains.collect());
    // Small objects are nearly points.
    let angle = (whole / 0.2).min(1.0) * std::f64::consts::FRAC_PI_2;
    let points = point(targets, place.position);
    let gains = gains.iter().zip(points);
    let gains = gains.map(|(large, point)| angle.cos() * f64::from(point) + angle.sin() * large);
    same_loudness(gains.collect()).iter().map(|&gain| gain as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Move, Object};
    use super::*;
    use Speaker::*;

    const ALL: [Speaker; 12] = [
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
    ];

    fn at(x: f32, y: f32, z: f32) -> Place {
        Place { position: [x, y, z], ..Place::MIDDLE }
    }

    fn frame(length: usize, moves: Vec<Move>) -> Frame {
        let object = Object { samples: vec![1.0; length], moves };
        let channels = vec![vec![0.25; length]];
        Frame::new(48000, &[LowFrequency], channels).with_objects(vec![object])
    }

    /// The gains for each speaker, for an object with full loudness.
    fn gains(speakers: &[Speaker], place: Place) -> Vec<(Speaker, f32)> {
        let renderer = Renderer::new(speakers);
        let gains = renderer.gains_for_place(&place);
        let all = renderer.speakers.iter().copied().zip(gains);
        all.filter(|(_, gain)| gain.abs() > 1e-4).collect()
    }

    #[test]
    fn an_object_at_a_speaker_is_only_there() {
        for speaker in ALL.into_iter().filter(|&speaker| speaker != LowFrequency) {
            let position = place_of(speaker).unwrap().0;
            let place = Place { position, ..Place::MIDDLE };
            let gains = gains(&ALL, place);
            assert_eq!(gains.len(), 1, "{speaker:?}: {gains:?}");
            assert_eq!(gains[0].0, speaker);
            assert!((gains[0].1 - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn an_object_is_as_loud_everywhere() {
        let steps = || (-4..=4).map(|i| i as f32 / 4.0);
        for size in [0.0, 0.1, 0.5, 1.0] {
            for x in steps() {
                for y in steps() {
                    for z in steps().filter(|&z| z >= 0.0) {
                        let place = Place { size: [size; 3], ..at(x, y, z) };
                        let power: f32 =
                            gains(&ALL, place).iter().map(|(_, gain)| gain * gain).sum();
                        assert!((power - 1.0).abs() < 1e-3, "{place:?}: {power}");
                    }
                }
            }
        }
    }

    #[test]
    fn large_objects_come_from_more_speakers() {
        let count = |size: f32| gains(&ALL, Place { size: [size; 3], ..at(-1.0, 1.0, 0.0) }).len();
        assert_eq!(count(0.0), 1);
        assert_eq!(count(1.0), 11);
    }

    #[test]
    fn some_objects_can_not_be_everywhere() {
        let place = Place { zone: Zone::NoSides, ..at(-1.0, 0.0, 0.0) };
        let speakers: Vec<_> = gains(&ALL, place).iter().map(|pair| pair.0).collect();
        assert_eq!(speakers, [FrontLeft, BackLeft]);
        let place = Place { can_be_above: false, ..at(-1.0, 1.0, 1.0) };
        assert_eq!(gains(&ALL, place)[0].0, FrontLeft);
        let place = Place { snap: true, ..at(-0.9, 0.9, 0.1) };
        assert_eq!(gains(&ALL, place), [(FrontLeft, 1.0)]);
        // It is not silent if no speaker is left.
        let place = Place { zone: Zone::NoFront, ..at(0.0, 1.0, 0.0) };
        assert_eq!(gains(&[FrontLeft, FrontRight], place).len(), 2);
    }

    #[test]
    fn an_object_can_be_two_sounds() {
        let gains = gains(&ALL, Place { split: 1.0, ..at(0.0, 1.0, 0.0) });
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(gains.len(), 2);
        assert!(gains[0].0 == FrontLeft && (gains[0].1 - half).abs() < 1e-5);
        assert!(gains[1].0 == FrontRight && (gains[1].1 - half).abs() < 1e-5);
    }

    #[test]
    fn an_object_moves_over_more_than_one_frame() {
        let mut renderer = Renderer::new(&ALL);
        let first = Move { start: 0, duration: 0, place: at(-1.0, 1.0, 0.0) };
        let second = Move { start: 5, duration: 9, place: at(1.0, 1.0, 0.0) };
        let output = renderer.render(&frame(10, vec![first, second]));
        assert_eq!(output.speakers(), ALL);
        assert!(output.objects().is_empty());
        assert_eq!(output.channels()[3], [0.25; 10]);
        // It is already there at the first sample.
        let left = &output.channels()[0];
        let right = &output.channels()[1];
        for i in 0..10usize {
            let goal = i.saturating_sub(4) as f32 / 10.0;
            assert!((right[i] - goal).abs() < 1e-5, "{i}: {right:?}");
            assert!((left[i] - (1.0 - goal)).abs() < 1e-5, "{i}: {left:?}");
        }
        let output = renderer.render(&frame(10, Vec::new()));
        let right = &output.channels()[1];
        for i in 0..10 {
            let goal = ((i + 6) as f32 / 10.0).min(1.0);
            assert!((right[i] - goal).abs() < 1e-5, "{i}: {right:?}");
        }
    }

    #[test]
    fn channels_go_to_the_nearest_speakers() {
        let channels = vec![vec![1.0; 4]; ALL.len()];
        let input = Frame::new(48000, &ALL, channels);
        let output = Renderer::new(&ALL).render(&input);
        assert_eq!(output, input);
        // The sides are used for the back, and the front ones for those above.
        let renderer = Renderer::new(&[FrontLeft, FrontRight, SideLeft, SideRight]);
        assert_eq!(renderer.gains_for_speaker(BackLeft), [0.0, 0.0, 1.0, 0.0]);
        let power = |speaker| -> f32 {
            renderer.gains_for_speaker(speaker).iter().map(|gain| gain * gain).sum()
        };
        assert!((power(TopFrontLeft) - 1.0).abs() < 1e-5);
        assert!((power(FrontCenter) - 1.0).abs() < 1e-5);
        assert_eq!(power(LowFrequency), 0.0);
    }

    #[test]
    fn there_can_be_no_speakers() {
        let moves = vec![Move { start: 99, duration: usize::MAX, place: at(0.0, 0.0, 0.0) }];
        for speakers in [&[][..], &[Unknown], &[LowFrequency], &[FrontCenter]] {
            let output = Renderer::new(speakers).render(&frame(10, moves.clone()));
            assert_eq!(output.channels().len(), speakers.len());
        }
    }
}
