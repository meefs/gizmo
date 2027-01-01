//! A preset with its four sounds as the firmware keeps it, to be edited as a
//! whole and sent back as one System Exclusive dump.
//!
//! A dump holds the same bytes as the edit buffer. So a sound with hundreds of
//! new values can go in as one message, which takes the firmware as long as
//! loading any preset from another instrument.

use crate::machine::Machine;
use crate::params::{OSCILLATOR_SIZE, PRESET, Param, SOUND, SOUND_SIZE, SOUNDS, offset};
use crate::params::{WAVE_CHECKSUMS, WAVE_GROUPS, WAVES};
use crate::settings::{EFFECT_CODES, EFFECTS, VARIATIONS};

/// Bytes of a preset in a dump.
pub const PRESET_LEN: usize = 0x19E;
/// Bytes of each sound, the last few of which the firmware does not use.
pub const SOUND_LEN: usize = 0x200;

/// The preset that Ensoniq named "Template Preset": the last of the second
/// factory bank, and the first of its four sounds.
const TEMPLATE: usize = 0x3_FA08;
const TEMPLATE_SOUNDS: usize = 0x4_F408;

/// Where a sound's record has the effect bus of all of it.
const BUS: usize = 0x3D;
const OWN_BUS: u8 = 0xFF;

/// What stands before a wave's checksum, for the waves from each number on.
const WAVE_CLASSES: [(usize, [u8; 2]); 11] = [
    (1, [0, 0x43]),
    (2, [0, 0x44]),
    (3, [0, 0x6E]),
    (4, [1, 0x4A]),
    (12, [1, 0x4B]),
    (21, [1, 0x4C]),
    (28, [1, 0x4D]),
    (42, [1, 0x4E]),
    (43, [1, 0x66]),
    (45, [1, 0x68]),
    (48, [1, 0x6A]),
];

/// The insert effect and the reverb of a preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects {
    pub effect: usize,
    /// -1 for the settings that the preset itself has for its effect.
    pub variation: i8,
    pub reverb: i8,
    pub effect_mix: u8,
    pub reverb_mix: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub preset: Vec<u8>,
    pub sounds: [Vec<u8>; SOUNDS],
}

impl Record {
    /// The operating system's own starting point for new presets.
    #[must_use]
    pub fn template(flash: &[u8]) -> Self {
        let part = |at: usize, len: usize| flash[at..at + len].to_vec();
        Self {
            preset: part(TEMPLATE, PRESET_LEN),
            sounds: [0, 1, 2, 3].map(|s| part(TEMPLATE_SOUNDS + s * SOUND_LEN, SOUND_LEN)),
        }
    }

    const fn at(osc: usize, id: u8) -> usize {
        osc * OSCILLATOR_SIZE + offset(id)
    }

    pub fn set(&mut self, sound: usize, osc: usize, p: &Param, value: i16) {
        let byte = &mut self.sounds[sound][Self::at(osc, p.id)];
        match p.id {
            // Two switches share a byte.
            74 => *byte = *byte & !1 | u8::from(value != 0),
            75 => *byte = *byte & !2 | u8::from(value != 0) << 1,
            _ => *byte = value as u8,
        }
    }

    /// Chooses panel wave `number`, from 1. `flash` has the list of the waves.
    pub fn set_wave(&mut self, flash: &[u8], sound: usize, osc: usize, number: usize) {
        let number = number.clamp(1, WAVES.len());
        let groups = flash[WAVE_CHECKSUMS..].as_chunks::<2>().0;
        let sum = groups
            .iter()
            .take(WAVE_GROUPS)
            .filter(|sum| **sum != [0; 2])
            .nth(number - 1);
        let class = WAVE_CLASSES.iter().rfind(|(from, _)| *from <= number);
        if let (Some(&[low, high]), Some(&(_, [a, b]))) = (sum, class) {
            let at = Self::at(osc, 51) - 1;
            self.sounds[sound][at..at + 4].copy_from_slice(&[a, b, high, low]);
        }
    }

    /// Whether sound `sound` plays.
    pub fn enable(&mut self, sound: usize, on: bool) {
        self.preset[0x1E + 8 * sound] = u8::from(on);
    }

    /// Lets a sound play on every key, at its own level and place.
    pub fn whole_keyboard(&mut self, sound: usize) {
        // Lowest and highest key, then behind the switch, the focus and the number.
        let at = 0x1C + 8 * sound;
        self.preset[at..at + 2].copy_from_slice(&[0, 127]);
    }

    /// The effect bus of a whole sound, or `None` when each oscillator has its own.
    #[must_use]
    pub fn bus(&self, sound: usize) -> Option<u8> {
        Some(self.sounds[sound][BUS]).filter(|bus| *bus != OWN_BUS)
    }

    /// Lets each oscillator of a sound use its own effect bus. Most factory sounds and the
    /// template are held on the insert effect.
    pub fn free_bus(&mut self, sound: usize) {
        self.sounds[sound][BUS] = OWN_BUS;
    }

    pub fn set_effects(&mut self, fx: Effects) {
        let effect = fx.effect.min(EFFECTS.len() - 1);
        let variation = fx.variation.clamp(-1, VARIATIONS[effect] as i8);
        self.preset[0x14A..0x14C].copy_from_slice(&EFFECT_CODES[effect].to_be_bytes());
        self.preset[0x14C] = variation as u8;
        self.preset[0x14D] = fx.reverb as u8;
        // The preset's own settings come with a mix of their own.
        let mix = if variation < 0 { 0x88 } else { 0x124 };
        for (at, mix) in [(mix, fx.effect_mix), (0xA4, fx.reverb_mix)] {
            self.preset[at..at + 2].copy_from_slice(&u16::from(mix).to_be_bytes());
        }
    }
}

impl Machine {
    /// The edit buffer as it is.
    #[must_use]
    pub fn record(&self) -> Record {
        let ram = &self.board.ram;
        let sound = |s: usize| {
            let mut sound = ram[SOUND + s * SOUND_SIZE..][..SOUND_SIZE].to_vec();
            sound.resize(SOUND_LEN, 0xFF);
            sound
        };
        Record {
            preset: ram[PRESET..][..PRESET_LEN].to_vec(),
            sounds: [0, 1, 2, 3].map(sound),
        }
    }
}
