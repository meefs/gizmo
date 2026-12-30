//! Sockets on the emulated chips, for modulation from outside (XMOD).
//!
//! A cable adds to a value after the chip has read it from its register, or to
//! a signal on its way into a chip. The firmware's memory is only read, to know
//! which oscillator a chip voice plays and what its envelopes and LFO do. No
//! register and no byte of memory is ever written, so a preset cannot pick up
//! an offset and the firmware never notices.
//!
//! See the section on XMOD in `docs/ARCHITECTURE.md` for how the places in
//! memory were found.

use crate::machine::FLASH_SIZE;
use crate::otto48::{Moves, VOICES};
use crate::params::{OSCILLATORS, SOUNDS};

/// Oscillators of a preset: two in each of four sounds.
pub const SLOTS: usize = SOUNDS * OSCILLATORS;
/// Mix busses that the effects listen to, in the order of the FX Bus setting.
pub const FX_BUSSES: usize = 6;

/// What can be moved in every oscillator.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Socket {
    /// Semitones on the address step.
    Pitch,
    /// Position in a Transwave, 1 for its whole length.
    Wave,
    /// Octaves on filter coefficient K1.
    Cutoff1,
    /// Octaves on filter coefficient K2.
    Cutoff2,
    /// Damping of the resonant modes, 1 for the whole range.
    Resonance,
    /// Factor on the output volume, less one.
    Level,
    /// Turns the stereo position, 1 from one side to the other.
    Pan,
}

pub const SOCKETS: usize = 7;

/// Signal of one cable over a block.
#[derive(Clone, Default, Debug)]
pub struct Cable {
    pub plugged: bool,
    pub signal: Vec<f32>,
}

impl Cable {
    #[inline]
    fn at(&self, frame: usize) -> Option<f32> {
        if self.plugged {
            self.signal.get(frame).copied()
        } else {
            None
        }
    }
}

/// Everything plugged in for one call of [`Machine::render_patched`], and what
/// can be heard during it.
///
/// [`Machine::render_patched`]: crate::machine::Machine::render_patched
#[derive(Clone, Default, Debug)]
pub struct Patchbay {
    pub sockets: [[Cable; SLOTS]; SOCKETS],
    /// Audio into the effects, where 1 is about as loud as a loud voice.
    pub busses: [Cable; FX_BUSSES],
    /// Audio into the line input, where 1 is full scale.
    pub line_in: Cable,
    /// Whether to record what each oscillator plays.
    pub listen: bool,
    /// Each oscillator after filter and volume, all its voices together.
    pub played: [Vec<f32>; SLOTS],
    voices: Voices,
    /// Whether the firmware's voices are where they are looked for.
    known: bool,
    /// The most that a cable raises the pitch of any voice, as a factor, or
    /// `None` if no cable ends there.
    raised: Option<f64>,
}

/// Level of a bus cable's 1 in the ESP2's 24-bit words.
const BUS_CABLE: f32 = 2_097_152.0;
/// Makes a loud voice about 1.
const PLAYED_GAIN: f32 = 4.0 / 65_536.0;

/// What the firmware has each chip voice play.
#[derive(Clone, Copy, Debug)]
struct Voices {
    slot: [Option<u8>; VOICES],
    waves: [Transwave; VOICES],
}

impl Default for Voices {
    fn default() -> Self {
        Self {
            slot: [None; VOICES],
            waves: [Transwave::default(); VOICES],
        }
    }
}

/// The frames of a Transwave in wave memory, in words. Other waves have none.
#[derive(Clone, Copy, Default, Debug)]
pub(crate) struct Transwave {
    first: u64,
    len: u64,
    count: u64,
}

impl Transwave {
    /// Distance from the word `at` to the same place in another frame, `by` of
    /// the wave's length away. Only whole frames, as the firmware moves it.
    #[must_use]
    pub(crate) fn shift(&self, at: u64, by: f32) -> i64 {
        if self.count < 2 || at < self.first {
            return 0;
        }
        let frame = (at - self.first) / self.len;
        if frame >= self.count {
            return 0;
        }
        let last = self.count as i64 - 1;
        let to = (frame as i64 + (by * last as f32).round() as i64).clamp(0, last);
        (to - frame as i64) * self.len as i64
    }
}

impl Patchbay {
    /// Makes room for blocks of `frames`, so that nothing allocates later.
    pub fn reserve(&mut self, frames: usize) {
        let cables = self.sockets.iter_mut().flatten().chain(&mut self.busses);
        for c in cables.chain([&mut self.line_in]) {
            c.signal.resize(frames, 0.0);
        }
        for p in &mut self.played {
            p.resize(frames, 0.0);
        }
    }

    pub fn unplug(&mut self) {
        let cables = self.sockets.iter_mut().flatten().chain(&mut self.busses);
        for c in cables.chain([&mut self.line_in]) {
            c.plugged = false;
        }
    }

    pub fn cable(&mut self, socket: Socket, slot: usize) -> &mut Cable {
        &mut self.sockets[socket as usize][slot]
    }

    /// Whether any cable ends at a voice.
    #[must_use]
    pub(crate) fn moves_voices(&self) -> bool {
        self.sockets.iter().flatten().any(|c| c.plugged)
    }

    /// Gets ready for one block.
    pub(crate) fn begin(&mut self, ram: &[u8], flash: &[u8]) {
        self.known = knows(ram, flash);
        let pitch = self.sockets[Socket::Pitch as usize].iter();
        let mut pitch = pitch.filter(|c| c.plugged && self.known).peekable();
        self.raised = pitch.peek().is_some().then(|| {
            let top = pitch.flat_map(|c| &c.signal).fold(0.0f32, |a, x| a.max(*x));
            f64::from(top.min(MOST_SEMITONES) / 12.0).exp2()
        });
    }

    pub(crate) const fn raised(&self) -> Option<f64> {
        self.raised
    }

    /// Looks up what the voices play now.
    pub(crate) fn follow(&mut self, ram: &[u8], flash: &[u8; FLASH_SIZE]) {
        let waves = self.sockets[Socket::Wave as usize]
            .iter()
            .any(|c| c.plugged);
        for i in 0..VOICES {
            let voice = Record::of(ram, i);
            self.voices.slot[i] = voice.slot().filter(|_| self.known).map(|s| s as u8);
            if waves {
                self.voices.waves[i] = voice.transwave(flash);
            }
        }
    }

    /// Sets what moves in every voice at `frame`.
    pub(crate) fn plug(&self, frame: usize, to: &mut Moves) {
        let mut at = [[None; SLOTS]; SOCKETS];
        for (at, cables) in at.iter_mut().zip(&self.sockets) {
            *at = core::array::from_fn(|s| cables[s].at(frame));
        }
        let [pitch, wave, cutoff1, cutoff2, resonance, level, pan] = &mut at;
        // Exponentials once for each oscillator, not for each voice.
        for x in pitch.iter_mut().flatten() {
            *x = (x.clamp(-MOST_SEMITONES, MOST_SEMITONES) / 12.0).exp2();
        }
        for x in cutoff1.iter_mut().chain(&mut *cutoff2).flatten() {
            *x = x.clamp(-MOST_OCTAVES, MOST_OCTAVES).exp2();
        }
        for x in level.iter_mut().flatten() {
            *x = (1.0 + *x).clamp(0.0, 2.0);
        }
        for i in 0..VOICES {
            let slot = self.voices.slot[i].map(usize::from);
            let get = |of: &[Option<f32>; SLOTS]| slot.and_then(|s| of[s]);
            to.moved[i] = slot.is_some_and(|s| at_any(&self.sockets, s));
            to.step[i] = get(pitch);
            to.wave[i] = get(wave).map(|by| (self.voices.waves[i], by));
            to.cutoff[i] = [get(cutoff1), get(cutoff2)];
            to.resonance[i] = get(resonance);
            to.level[i] = get(level);
            to.pan[i] = get(pan);
        }
    }

    /// Adds the audio that goes straight into bus `n`.
    #[inline]
    pub(crate) fn bus_input(&self, n: usize, frame: usize) -> f32 {
        self.busses
            .get(n)
            .and_then(|c| c.at(frame))
            .map_or(0.0, |x| x * BUS_CABLE)
    }

    #[inline]
    pub(crate) fn line_input(&self, frame: usize) -> f32 {
        self.line_in.at(frame).unwrap_or(0.0)
    }

    /// Records what the voices of each oscillator play.
    pub(crate) fn hear(&mut self, frame: usize, voices: &[f32; VOICES]) {
        let mut sum = [0.0; SLOTS];
        for (slot, x) in self.voices.slot.iter().zip(voices) {
            if let Some(s) = slot {
                sum[usize::from(*s)] += x;
            }
        }
        for (to, x) in self.played.iter_mut().zip(sum) {
            if let Some(to) = to.get_mut(frame) {
                *to = x * PLAYED_GAIN;
            }
        }
    }
}

const MOST_SEMITONES: f32 = 120.0;
const MOST_OCTAVES: f32 = 16.0;

fn at_any(sockets: &[[Cable; SLOTS]; SOCKETS], slot: usize) -> bool {
    sockets.iter().any(|cables| cables[slot].plugged)
}

// ---- the firmware's voices ---------------------------------------------------

/// RAM starts here for the firmware.
const RAM: u32 = 0x0BE0_0000;
/// One record for each voice of the chip, in the chip's order.
const RECORDS: usize = 0x1_6958;
const RECORD: usize = 0x16E;
/// The firmware's own list of pointers to them.
const RECORD_LIST: usize = 0x8058;
/// First oscillator in the edit buffer, distance between sounds and between
/// the oscillators of one.
const OSCILLATOR: u32 = RAM + 0x2_A40C;
const SOUND_SIZE: u32 = 0x1F4;
const OSCILLATOR_SIZE: u32 = 0xB4;
/// The routine that a voice is updated by while it plays; an idle one has
/// another.
const PLAYING: u32 = 0x1_C2B0;
/// First of the parts that notes and controllers go to.
const PART: usize = 0xF978;

/// Fields of a voice record.
mod field {
    pub const PART: usize = 0x04;
    pub const OSCILLATOR: usize = 0x08;
    pub const WAVE: usize = 0x18;
    pub const WAVE_BASE: usize = 0x3E;
    pub const AGE: usize = 0x50;
    pub const UPDATE: usize = 0x5A;
    /// What the preset uses, one bit each; the firmware leaves out the rest.
    pub const USED: usize = 0x8A;
    pub const NOISE: usize = 0xF6;
    pub const SMOOTH_NOISE: usize = 0xF8;
    pub const ENVELOPES: [usize; 3] = [0xFE, 0x112, 0x126];
    pub const LFO: usize = 0x13A;
}

/// Where the instructions are that read those fields for the firmware's own
/// modulation, and the FNV-1a checksum of them all. A version that has others
/// there may keep its voices in another way, so nothing is read from it.
const READERS: [usize; 7] = [
    0x1_A758,
    0x1_A768,
    0x1_A77C,
    0x1_A790,
    0x1_A9B0,
    0x1_A9C0,
    PLAYING as usize,
];
const READERS_SUM: u64 = 0x9788_7337_FB0A_C2B6;

fn checksum(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xCBF2_9CE4_8422_2325, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3)
    })
}

fn long(memory: &[u8], at: usize) -> u32 {
    memory
        .get(at..)
        .and_then(|m| m.first_chunk())
        .map_or(0, |b| u32::from_be_bytes(*b))
}

fn word(memory: &[u8], at: usize) -> i16 {
    memory
        .get(at..)
        .and_then(|m| m.first_chunk())
        .map_or(0, |b| i16::from_be_bytes(*b))
}

/// Whether this firmware keeps its voices where they are looked for.
#[must_use]
pub fn knows(ram: &[u8], flash: &[u8]) -> bool {
    let readers = READERS
        .into_iter()
        .flat_map(|at| long(flash, at).to_be_bytes());
    checksum(readers) == READERS_SUM
        && (0..VOICES)
            .all(|i| long(ram, RECORD_LIST + 4 * i) as usize == RAM as usize + RECORDS + RECORD * i)
}

struct Record<'a> {
    ram: &'a [u8],
    at: usize,
}

impl<'a> Record<'a> {
    const fn of(ram: &'a [u8], voice: usize) -> Self {
        Self {
            ram,
            at: RECORDS + RECORD * voice,
        }
    }

    fn long(&self, field: usize) -> u32 {
        long(self.ram, self.at + field)
    }

    /// The oscillator it plays, if it does.
    fn slot(&self) -> Option<usize> {
        if self.long(field::UPDATE) != PLAYING {
            return None;
        }
        let at = self.long(field::OSCILLATOR).checked_sub(OSCILLATOR)?;
        let (sound, rest) = ((at / SOUND_SIZE) as usize, at % SOUND_SIZE);
        let osc = (rest / OSCILLATOR_SIZE) as usize;
        (sound < SOUNDS && osc < OSCILLATORS && rest.is_multiple_of(OSCILLATOR_SIZE))
            .then_some(OSCILLATORS * sound + osc)
    }

    fn transwave(&self, flash: &[u8]) -> Transwave {
        /// Play mode of waves whose loop moves on from frame to frame.
        const FRAMES: u8 = 6;
        let zone = self.long(field::WAVE) as usize;
        if flash.get(zone + 1).is_none_or(|mode| mode & 7 != FRAMES) {
            return Transwave::default();
        }
        // Sixteenths of a word: end of the first frame, its start, end of all.
        let [end, start, last] = [4, 8, 12].map(|n| u64::from(long(flash, zone + n) >> 4));
        let len = end.saturating_sub(start);
        Transwave {
            first: u64::from(self.long(field::WAVE_BASE)) + start,
            len: len.max(1),
            count: last.saturating_sub(start).checked_div(len).unwrap_or(0),
        }
    }
}

// ---- what can be heard ---------------------------------------------------------

/// Modulators of one oscillator, those of the voice that started last. They
/// rest at 0 while no voice plays it, and those that nothing in the preset
/// listens to always do, since the firmware does not run them. It updates each
/// voice every 12 to 25 ms.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Modulators {
    /// -1 to 1, after its depth and delay.
    pub lfo: f32,
    /// 0 to 1.
    pub envelopes: [f32; 3],
    /// -1 to 1.
    pub noise: f32,
    pub smooth_noise: f32,
}

/// Controllers as the firmware keeps them for the part that played last, 0 to
/// 1, the bend wheel -1 to 1.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Controllers {
    pub wheel: f32,
    pub pedal: f32,
    pub sustain: f32,
    pub sostenuto: f32,
    pub pressure: f32,
    pub system: [f32; 4],
    pub bend: f32,
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Signals {
    pub slots: [Modulators; SLOTS],
    pub controllers: Controllers,
}

/// Reads what the firmware has worked out. Nothing is known of a firmware that
/// [`knows`] does not know.
#[must_use]
pub fn signals(ram: &[u8]) -> Signals {
    let bipolar = |at| f32::from(word(ram, at)) / 32_768.0;
    let mut out = Signals::default();
    let mut newest = [None::<(u16, usize)>; SLOTS];
    for i in 0..VOICES {
        let voice = Record::of(ram, i);
        if let Some(s) = voice.slot() {
            // In steps of 50 ms.
            let age = word(ram, voice.at + field::AGE) as u16;
            if newest[s].is_none_or(|(a, _)| age < a) {
                newest[s] = Some((age, i));
            }
        }
    }
    for (to, newest) in out.slots.iter_mut().zip(newest) {
        let Some((_, i)) = newest else { continue };
        let at = Record::of(ram, i).at;
        // A modulator that is left out keeps what an earlier note left there.
        let used = word(ram, at + field::USED);
        let runs = |bits: i16, x: f32| if used & bits != 0 { x } else { 0.0 };
        // The low byte only keeps slow stages exact.
        let [one, two, three] = field::ENVELOPES
            .map(|e| ((long(ram, at + e) as i32 >> 8) as f32 / 32_767.0).clamp(0.0, 1.0));
        *to = Modulators {
            lfo: runs(1 << 2, bipolar(at + field::LFO)),
            // The third shapes the volume and always runs.
            envelopes: [runs(1 << 5, one), runs(1 << 6, two), three],
            noise: runs(3 << 3, bipolar(at + field::NOISE)),
            smooth_noise: runs(3 << 3, bipolar(at + field::SMOOTH_NOISE)),
        };
    }
    let part = newest
        .iter()
        .flatten()
        .min()
        .map(|&(_, i)| Record::of(ram, i).long(field::PART).wrapping_sub(RAM) as usize)
        .filter(|&p| p < ram.len())
        .unwrap_or(PART);
    let seven = |n: usize| f32::from(ram.get(part + n).map_or(0, |b| b & 127)) / 127.0;
    out.controllers = Controllers {
        wheel: seven(0x01),
        pedal: seven(0x04),
        sustain: seven(0x40),
        sostenuto: seven(0x42),
        pressure: seven(0x1B8),
        system: [0x1B4, 0x1B5, 0x1B6, 0x1B7].map(seven),
        // 0x4000 is the middle.
        bend: (f32::from(word(ram, part + 0x1C4)) / 16_384.0 - 1.0).clamp(-1.0, 1.0),
    };
    out
}
