//! The randomizer: a trained network says the values, and they go to the
//! instrument as one preset.

use gizmo_core::machine::Machine;
use gizmo_core::params::{KEYS, OSCILLATORS};
use gizmo_core::record::Record;
use gizmo_core::settings::VARIATION;

use crate::banks::Dump;
use crate::igfx_map::LAYERS;
use crate::patch::{Patch, Target};

/// Makes room for a sound that is new from top to bottom: only its layers
/// play, on the whole keyboard and at every velocity.
pub fn clear(patch: &mut Patch) {
    // Not the settings that the preset before had for its own effect.
    patch.set(Target::Setting(VARIATION as u8), 0);
    for s in 0..patch.sounds.len() as u8 {
        if usize::from(s) >= LAYERS {
            patch.set(Target::Enable(s), 0);
            continue;
        }
        for osc in 0..OSCILLATORS as u8 {
            for p in KEYS {
                let value = match p.name {
                    "Key High" | "Velocity High" | "Trigger High" => 127,
                    "Pitch Bend" | "Sustain Pedal" => 1,
                    _ => 0,
                };
                patch.set(
                    Target::Osc {
                        sound: s,
                        osc,
                        id: p.id,
                    },
                    value,
                );
            }
        }
    }
}

/// The preset that makes the instrument play `patch`. A `new` sound starts from the operating
/// system's template, so that nothing of the sound before is left in it.
#[must_use]
pub fn record(m: &Machine, patch: &Patch, new: bool) -> Record {
    let flash = m.memory().0;
    let mut record = m.record();
    if new {
        let template = Record::template(flash);
        for s in 0..LAYERS {
            record.sounds[s].clone_from(&template.sounds[s]);
            record.whole_keyboard(s);
            record.free_bus(s);
        }
    }
    patch.write(flash, &mut record);
    record
}

/// [`record`] as the message to send, under a name.
#[must_use]
pub fn dump(m: &Machine, patch: &Patch, new: bool, name: &str) -> Dump {
    Dump::of_record(&record(m, patch, new), name)
}

/// Native samples until the instrument has a dump in, at 14.2 a byte on the wire. An effect may
/// still be loading then; [`Machine::takes_effects`] tells.
#[must_use]
pub fn ready_after(dump: &Dump) -> usize {
    dump.bytes.len() * 15 + 13_230
}
