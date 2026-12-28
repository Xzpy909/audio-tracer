//! Sounds that have a place in the room instead of a speaker, as in Dolby Atmos.
//!
//! Decoders only give them if they are asked to, with `set_objects`. Then a [`Frame`] has the sounds
//! for speakers in [`Frame::channels`], often only the low frequencies, and all others in
//! [`Frame::objects`]. Without that, all sounds are in the channels.
//!
//! A [`Renderer`] turns the objects into channels for the speakers there are. Programs can also do that
//! on their own, for example for headphones:
//!
//! ```no_run
//! use audio_tracer::truehd::{Decoder, TrueHdReader};
//!
//! let file = std::fs::read("moonforge.thd")?;
//! let mut decoder = Decoder::new();
//! decoder.set_objects(true);
//! for packet in TrueHdReader::new(&file) {
//!     let frame = decoder.decode(packet?)?;
//!     for (i, object) in frame.objects().iter().enumerate() {
//!         for step in object.moves() {
//!             println!("Object {i} goes to {:?}", step.place.position);
//!         }
//!     }
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`Frame`]: crate::Frame
//! [`Frame::channels`]: crate::Frame::channels
//! [`Frame::objects`]: crate::Frame::objects

pub(crate) mod metadata;
mod renderer;
pub(crate) mod scene;

pub use renderer::Renderer;

/// The sound of one object in a [`Frame`](crate::Frame).
///
/// An object has the same number in all frames of a stream, until the number of objects changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub(crate) samples: Vec<f32>,
    pub(crate) moves: Vec<Move>,
}

impl Object {
    /// The samples, as many as each channel of the frame has. How loud they are to be played is in
    /// [`Place::gain`].
    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// When the object goes to another place, in the order of time. Without any, it stays where it
    /// is, or goes on with its last move.
    ///
    /// The first frame of a stream has a place for all objects, and so has the first one after
    /// `reset`.
    pub fn moves(&self) -> &[Move] {
        &self.moves
    }
}

/// An object goes to another place.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Move {
    /// The sample of the frame at which the object starts to move.
    pub start: usize,
    /// How many samples it takes, which can be more than the frame has. It is 0 if the object is
    /// there at once.
    pub duration: usize,
    /// Where it is then.
    pub place: Place,
}

/// Where an object is, and how it is to be played.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Place {
    /// The place in the room. All three numbers are from -1 to 1:
    ///
    /// - from the left to the right wall
    /// - from the back to the front wall
    /// - the height, where 0 is at the ears of the listener and 1 is at the ceiling
    ///
    /// The listener is at `[0.0, 0.0, 0.0]`.
    pub position: [f32; 3],
    /// How wide, deep and high it is. It is a point for 0, and fills the room for 1.
    pub size: [f32; 3],
    /// The samples have to be multiplied by this.
    pub gain: f32,
    /// If this is more than 0, the object is two sounds at the left and right of its place. For 1, they
    /// are as far from each other as the walls.
    pub split: f32,
    /// Whether it should come from only one speaker, the nearest one.
    pub snap: bool,
    /// The speakers that can play it.
    pub zone: Zone,
    /// Whether speakers above the listener can play it.
    pub can_be_above: bool,
}

impl Place {
    /// The place that is used if a stream does not say one.
    pub(crate) const MIDDLE: Place = Place {
        position: [0.0; 3],
        size: [0.0; 3],
        gain: 1.0,
        split: 0.0,
        snap: false,
        zone: Zone::All,
        can_be_above: true,
    };
}

/// The speakers that can play an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Zone {
    /// All speakers.
    All,
    /// All but those at the back.
    NoBack,
    /// All but those at the sides.
    NoSides,
    /// Only the center speaker, those at the back and those above.
    CenterAndBack,
    /// Only those at the front and those above.
    Front,
    /// All but those at the front.
    NoFront,
}
