//! The randomizer: a trained network says the values, and they go to the
//! instrument as one preset.

use gizmo_core::machine::Machine;
use gizmo_core::params::{KEYS, OSCILLATORS};
use gizmo_core::record::Record;
use gizmo_core::settings::VARIATION;

use zerosize_randomize::ui::IgfxUiState;
use zerosize_randomize::{IgfxModel, IgfxSynth, no_limits};

use crate::banks::Dump;
use crate::igfx_map::{
    IGFX_RACKS, IGFX_SCHEMA_HASH, IGFX_SLOTS, LAYERS, NEUTRAL_PARAMS, OCTAVE_PARAMS,
    apply_igfx_params_scoped, extract_igfx_params,
};
use crate::patch::{Patch, Target};

/// The trained network. It holds nothing of the instrument's own software or presets.
pub const MODEL_BYTES: &[u8] = include_bytes!("../assets/igfx.igfx");

pub const SYNTH: IgfxSynth = IgfxSynth {
    schema_hash: IGFX_SCHEMA_HASH,
    slots: IGFX_SLOTS,
    racks: IGFX_RACKS,
    octaves: OCTAVE_PARAMS,
    neutral: NEUTRAL_PARAMS,
    limits: no_limits,
};

/// # Panics
/// If the model is for another parameter list, which the tests rule out.
#[must_use]
pub fn load_model() -> IgfxModel {
    IgfxModel::from_bytes(MODEL_BYTES, SYNTH).expect("the model is for this parameter list")
}

/// A generated patch.
#[derive(Clone, Debug)]
pub struct Random {
    pub patch: Patch,
    /// Nothing is left of the sound before.
    pub new: bool,
}

/// From this amount on a sound of scope ALL is a new one. Below, it is a variation of the sound
/// before and keeps its other layers.
const NEW_FROM: f32 = 0.5;

/// Makes up a sound of the chosen type, or nothing at an amount of 0.
pub fn generate(state: &mut IgfxUiState, now: &Patch) -> Option<Random> {
    let amount = state.amount;
    if amount <= 0.0 {
        return None;
    }
    let mut patch = now.clone();
    let new = state.scope == 0 && amount >= NEW_FROM;
    if new {
        clear(&mut patch);
        // Sixteen characters are all that a name can have.
        patch.name = format!("RND {}", state.category.label());
    }
    let scope = state.scope as u8;
    let values = state.model.generate_blended_stratified(
        state.category,
        amount,
        scope,
        &extract_igfx_params(now),
        &mut state.deck,
        &mut state.rng,
    );
    apply_igfx_params_scoped(&mut patch, &values, scope);
    Some(Random { patch, new })
}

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
