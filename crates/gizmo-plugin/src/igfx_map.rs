//! The one place that knows which parameters RANDOM sets and in which order.
//! The list for training is generated from it, so the network and the plugin
//! cannot disagree. A change here means that the model has to be trained again.
//!
//! RANDOM makes a whole preset of two sounds, each of two oscillators. What is
//! the player's own stays as it is: key ranges and triggers, the arpeggiator
//! and the tempo, and everything that belongs to the instrument.

use std::sync::LazyLock;

use gizmo_core::params::{ENVELOPES, FILTER_1, FILTER_2, KEYS, LEVEL, LFO, NOISE, OSCILLATORS};
use gizmo_core::params::{PITCH, Param, WAVE, WAVES};
use gizmo_core::settings::{EFFECT, FX_MIX, REVERB, REVERB_MIX, SETTINGS, VARIATION, VARIATIONS};

use zerosize_randomize::{NeutralParam, OctaveParam};

use crate::patch::{Patch, Target};

/// Sounds of a preset that RANDOM makes. The others stay silent.
pub const LAYERS: usize = 2;

/// What SCOPE offers.
pub const SCOPES: [&str; 6] = ["ALL", "WAVE", "FILTER", "ENV", "MOD", "FX"];
const WAVE_SCOPE: u8 = 1;
const FILTER_SCOPE: u8 = 2;
const ENV_SCOPE: u8 = 3;
const MOD_SCOPE: u8 = 4;
const FX_SCOPE: u8 = 5;

/// The last effect is the vocoder, which is silent without a line input.
const LAST_EFFECT: i16 = 39;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub kind: &'static str,
    pub min: i16,
    pub max: i16,
    /// What a good plain patch has.
    pub default: i16,
    /// Index into [`SCOPES`].
    pub scope: u8,
    pub target: Target,
}

/// `Vel > Release` becomes `vel_release`.
fn slug(name: &str) -> String {
    let words = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty());
    words.collect::<Vec<_>>().join("_").to_lowercase()
}

/// How a parameter is learned. Choices without an order have a place each, unless they are many.
fn kind(group: &str, p: &Param) -> &'static str {
    match (group, p.name) {
        (_, name) if p.max - p.min == 1 && name != "Shift Mode" => "switch",
        ("lfo", "Shape")
        | ("filter1", "Mode")
        | ("level", "FX Bus" | "Rolloff Mode")
        | ("wave", "Shift Mode")
        | ("env1" | "env2" | "env3", "Mode") => "enum",
        _ => "integer",
    }
}

/// The plain patch: one sawtooth, open filters, through a light delay and chorus.
fn default(group: &str, p: &Param, sound: usize, osc: usize) -> i16 {
    let v = match (group, p.name) {
        ("level", "Oscillator") => i16::from(osc == 0),
        ("level", "Volume") => -6 * sound as i16,
        ("level", "Rolloff Key") | ("filter1" | "filter2", "Track Break") => 60,
        ("pitch", "Key Track") => 17,
        ("filter1", "Mode") => 4,
        ("filter1" | "filter2", "Cutoff") => 127,
        ("filter1", "Link") => 1,
        ("env1" | "env2" | "env3", "Attack Level" | "Level 2" | "Level 3" | "Sustain") => 127,
        ("env1" | "env2" | "env3", "Release") => 20,
        ("env1" | "env2" | "env3", "Vel > Levels") => 25,
        ("env1" | "env2" | "env3", "Vel Curve") => 4,
        ("lfo", "Rate") => 57,
        ("noise", "Noise Rate") => 64,
        _ => 0,
    };
    v.clamp(p.min, p.max)
}

/// What moves a control, and how far: `Mod Source`, `Vol Mod Amount`, `LFO Amount` and so on.
fn is_modulation(name: &str) -> bool {
    let slug = slug(name);
    slug == "lfo_amount"
        || ["mod_source", "mod_amount", "mod_range"]
            .iter()
            .any(|end| slug.ends_with(end))
}

fn oscillator(sound: usize, osc: usize) -> impl Iterator<Item = Entry> {
    let (s, o) = (sound as u8, osc as u8);
    let name = format!("s{}.o{}", sound + 1, osc + 1);
    let wave = Entry {
        id: format!("{name}.wave.number"),
        kind: "integer",
        min: 1,
        max: WAVES.len() as i16,
        default: 1,
        scope: WAVE_SCOPE,
        target: Target::Wave { sound: s, osc: o },
    };
    let voice = KEYS.iter().position(|p| p.name == "Voice Mode");
    let voice = &KEYS[voice.map_or(0..0, |i| i..i + 1)];
    let groups = [
        ("level", LEVEL, WAVE_SCOPE),
        ("voice", voice, WAVE_SCOPE),
        ("pitch", PITCH, WAVE_SCOPE),
        ("wave", WAVE, WAVE_SCOPE),
        ("filter1", FILTER_1, FILTER_SCOPE),
        ("filter2", FILTER_2, FILTER_SCOPE),
        ("env1", ENVELOPES[0], ENV_SCOPE),
        ("env2", ENVELOPES[1], ENV_SCOPE),
        ("env3", ENVELOPES[2], ENV_SCOPE),
        ("lfo", LFO, MOD_SCOPE),
        ("noise", NOISE, MOD_SCOPE),
    ];
    let rest = groups.into_iter().flat_map(move |(group, params, scope)| {
        let name = name.clone();
        // Only filter 1 resonates, whatever filter 2 is set to.
        let heard = params
            .iter()
            .filter(move |p| (group, p.name) != ("filter2", "Resonance"));
        heard.map(move |p| Entry {
            id: format!("{name}.{group}.{}", slug(p.name)),
            kind: kind(group, p),
            min: p.min,
            max: p.max,
            default: default(group, p, sound, osc),
            // An LFO is only heard through the amounts, wherever the panel shows them.
            scope: if is_modulation(p.name) {
                MOD_SCOPE
            } else {
                scope
            },
            target: Target::Osc {
                sound: s,
                osc: o,
                id: p.id,
            },
        })
    });
    std::iter::once(wave).chain(rest)
}

/// Every randomized parameter, in the network's order.
pub static ENTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    let layers = (0..LAYERS).flat_map(|s| {
        let on = Entry {
            id: format!("s{}.on", s + 1),
            kind: "switch",
            min: 0,
            max: 1,
            default: i16::from(s == 0),
            scope: WAVE_SCOPE,
            target: Target::Enable(s as u8),
        };
        std::iter::once(on).chain((0..OSCILLATORS).flat_map(move |o| oscillator(s, o)))
    });
    // A preset's own effect settings are no choice of the panel, so variations start at 0.
    let effects = [
        ("fx.effect", EFFECT, (0, LAST_EFFECT), 19),
        ("fx.variation", VARIATION, (0, SETTINGS[VARIATION].max), 0),
        ("fx.reverb", REVERB, (0, SETTINGS[REVERB].max), 0),
        ("fx.effect_mix", FX_MIX, (0, 127), 40),
        ("fx.reverb_mix", REVERB_MIX, (0, 127), 100),
    ];
    let effects = effects.map(|(id, i, (min, max), default)| Entry {
        id: id.into(),
        kind: "integer",
        min,
        max,
        default,
        scope: FX_SCOPE,
        target: Target::Setting(i as u8),
    });
    layers.chain(effects).collect()
});

/// The randomized values of a patch, in the network's order.
#[must_use]
pub fn extract_igfx_params(patch: &Patch) -> Vec<f32> {
    let value = |e: &Entry| f32::from(patch.get(e.target).clamp(e.min, e.max));
    ENTRIES.iter().map(value).collect()
}

/// Writes back what differs from the values the patch has, only in `scope` unless that is 0. So a
/// value outside the list's range, such as a preset's own effect settings, stays until it is moved.
pub fn apply_igfx_params_scoped(patch: &mut Patch, values: &[f32], scope: u8) {
    let before = extract_igfx_params(patch);
    let effect = patch.get(Target::Setting(EFFECT as u8));
    for ((e, &v), was) in ENTRIES.iter().zip(values).zip(before) {
        if (scope == 0 || e.scope == scope) && v.round() != was {
            patch.set(e.target, (v.round() as i16).clamp(e.min, e.max));
        }
    }
    // Every effect has another number of variations, and only one has the preset's own.
    let chosen = patch.get(Target::Setting(EFFECT as u8));
    let variation = Target::Setting(VARIATION as u8);
    let last = VARIATIONS[chosen.clamp(0, 40) as usize];
    let least = if chosen == effect { -1 } else { 0 };
    patch.set(variation, patch.get(variation).clamp(least, last));
}

/// What `igfx/param_manifest.json` holds, for the training.
#[must_use]
pub fn manifest_json() -> String {
    let randomized = ENTRIES.iter().map(|e| {
        serde_json::json!({"id": e.id, "name": e.id, "kind": e.kind, "min": e.min, "max": e.max,
            "default": e.default, "scope": SCOPES[usize::from(e.scope)], "randomize": true})
    });
    let left = KEYS.iter().filter(|p| p.name != "Voice Mode").map(|p| {
        let id = format!("keys.{}", slug(p.name));
        (id, p.min, p.max)
    });
    let resonance = ("filter2.resonance".into(), 0, 50);
    let settings = SETTINGS.iter().skip(REVERB_MIX + 1);
    let settings = settings.map(|s| (format!("panel.{}", slug(s.name)), s.min, s.max));
    let fixed = left
        .chain([resonance])
        .chain(settings)
        .map(|(id, min, max)| {
            serde_json::json!({"id": id, "name": id, "kind": "integer", "min": min, "max": max,
            "default": min.max(0), "scope": "ALL", "randomize": false})
        });
    let params: Vec<_> = randomized.chain(fixed).collect();
    let manifest = serde_json::json!({"synth": "gizmo", "plugin_crate": "gizmo_plugin",
        "polyphony": 48, "sample_rate": 48_000, "scopes": SCOPES, "params": params});
    serde_json::to_string_pretty(&manifest).expect("plain data")
}

// What `randomizer install` prints, from igfx/profile.toml.
pub const IGFX_SCHEMA_HASH: u64 = 0xB2BD5E46D9241B40;
pub const IGFX_SLOTS: usize = 128;
pub const IGFX_RACKS: usize = 8;
pub const OCTAVE_PARAMS: &[OctaveParam] = &[
    OctaveParam {
        index: 14,
        center: 0.0,
        step: 12.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.semitone
    OctaveParam {
        index: 116,
        center: 0.0,
        step: 12.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.semitone
    OctaveParam {
        index: 219,
        center: 0.0,
        step: 12.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.semitone
    OctaveParam {
        index: 321,
        center: 0.0,
        step: 12.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.semitone
];
pub const NEUTRAL_PARAMS: &[NeutralParam] = &[
    NeutralParam {
        index: 16,
        value: 17.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.key_track
    NeutralParam {
        index: 118,
        value: 17.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.key_track
    NeutralParam {
        index: 221,
        value: 17.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.key_track
    NeutralParam {
        index: 323,
        value: 17.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.key_track
    NeutralParam {
        index: 15,
        value: 0.0,
        within: 14.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.fine
    NeutralParam {
        index: 117,
        value: 0.0,
        within: 14.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.fine
    NeutralParam {
        index: 220,
        value: 0.0,
        within: 14.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.fine
    NeutralParam {
        index: 322,
        value: 0.0,
        within: 14.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.fine
    NeutralParam {
        index: 19,
        value: 0.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.env_1_amount
    NeutralParam {
        index: 121,
        value: 0.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.env_1_amount
    NeutralParam {
        index: 224,
        value: 0.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.env_1_amount
    NeutralParam {
        index: 326,
        value: 0.0,
        within: 0.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.env_1_amount
    NeutralParam {
        index: 20,
        value: 0.0,
        within: 6.0,
        categories: &[0, 1, 2, 3, 4, 7],
    }, // s1.o1.pitch.lfo_amount
    NeutralParam {
        index: 122,
        value: 0.0,
        within: 6.0,
        categories: &[0, 1, 2, 3, 4, 7],
    }, // s1.o2.pitch.lfo_amount
    NeutralParam {
        index: 225,
        value: 0.0,
        within: 6.0,
        categories: &[0, 1, 2, 3, 4, 7],
    }, // s2.o1.pitch.lfo_amount
    NeutralParam {
        index: 327,
        value: 0.0,
        within: 6.0,
        categories: &[0, 1, 2, 3, 4, 7],
    }, // s2.o2.pitch.lfo_amount
    NeutralParam {
        index: 22,
        value: 0.0,
        within: 8.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.mod_amount
    NeutralParam {
        index: 124,
        value: 0.0,
        within: 8.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.mod_amount
    NeutralParam {
        index: 227,
        value: 0.0,
        within: 8.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.mod_amount
    NeutralParam {
        index: 329,
        value: 0.0,
        within: 8.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.mod_amount
    NeutralParam {
        index: 18,
        value: 0.0,
        within: 40.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o1.pitch.glide_time
    NeutralParam {
        index: 120,
        value: 0.0,
        within: 40.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s1.o2.pitch.glide_time
    NeutralParam {
        index: 223,
        value: 0.0,
        within: 40.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o1.pitch.glide_time
    NeutralParam {
        index: 325,
        value: 0.0,
        within: 40.0,
        categories: &[0, 1, 2, 3, 4, 6, 7],
    }, // s2.o2.pitch.glide_time
    NeutralParam {
        index: 20,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o1.pitch.lfo_amount
    NeutralParam {
        index: 93,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o1.lfo.depth
    NeutralParam {
        index: 98,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o1.lfo.depth_amount
    NeutralParam {
        index: 122,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o2.pitch.lfo_amount
    NeutralParam {
        index: 195,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o2.lfo.depth
    NeutralParam {
        index: 200,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s1.o2.lfo.depth_amount
    NeutralParam {
        index: 225,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o1.pitch.lfo_amount
    NeutralParam {
        index: 298,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o1.lfo.depth
    NeutralParam {
        index: 303,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o1.lfo.depth_amount
    NeutralParam {
        index: 327,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o2.pitch.lfo_amount
    NeutralParam {
        index: 400,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o2.lfo.depth
    NeutralParam {
        index: 405,
        value: 0.0,
        within: 0.0,
        categories: &[6],
    }, // s2.o2.lfo.depth_amount
    NeutralParam {
        index: 84,
        value: 62.0,
        within: 14.0,
        categories: &[2],
    }, // s1.o1.env3.release
    NeutralParam {
        index: 186,
        value: 62.0,
        within: 14.0,
        categories: &[2],
    }, // s1.o2.env3.release
    NeutralParam {
        index: 289,
        value: 62.0,
        within: 14.0,
        categories: &[2],
    }, // s2.o1.env3.release
    NeutralParam {
        index: 391,
        value: 62.0,
        within: 14.0,
        categories: &[2],
    }, // s2.o2.env3.release
    NeutralParam {
        index: 75,
        value: 64.0,
        within: 64.0,
        categories: &[0, 1, 2, 3, 4, 6, 7, 5, 8, 13, 15, 16],
    }, // s1.o1.env3.vel_release
    NeutralParam {
        index: 177,
        value: 64.0,
        within: 64.0,
        categories: &[0, 1, 2, 3, 4, 6, 7, 5, 8, 13, 15, 16],
    }, // s1.o2.env3.vel_release
    NeutralParam {
        index: 280,
        value: 64.0,
        within: 64.0,
        categories: &[0, 1, 2, 3, 4, 6, 7, 5, 8, 13, 15, 16],
    }, // s2.o1.env3.vel_release
    NeutralParam {
        index: 382,
        value: 64.0,
        within: 64.0,
        categories: &[0, 1, 2, 3, 4, 6, 7, 5, 8, 13, 15, 16],
    }, // s2.o2.env3.vel_release
    NeutralParam {
        index: 4,
        value: 0.0,
        within: 16.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s1.o1.level.pan
    NeutralParam {
        index: 106,
        value: 0.0,
        within: 16.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s1.o2.level.pan
    NeutralParam {
        index: 209,
        value: 0.0,
        within: 16.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s2.o1.level.pan
    NeutralParam {
        index: 311,
        value: 0.0,
        within: 16.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s2.o2.level.pan
    NeutralParam {
        index: 9,
        value: 0.0,
        within: 12.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s1.o1.level.pan_mod_amount
    NeutralParam {
        index: 111,
        value: 0.0,
        within: 12.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s1.o2.level.pan_mod_amount
    NeutralParam {
        index: 214,
        value: 0.0,
        within: 12.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s2.o1.level.pan_mod_amount
    NeutralParam {
        index: 316,
        value: 0.0,
        within: 12.0,
        categories: &[3, 4, 5, 6, 7, 8, 11, 14, 15, 16],
    }, // s2.o2.level.pan_mod_amount
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The training reads the list from a file, which has to be written again after a change.
    #[test]
    fn the_file_for_the_training_is_this_list() {
        let file = include_str!("../../../igfx/param_manifest.json");
        let json = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(json(file), json(&manifest_json()));
    }

    #[test]
    fn the_list_has_every_parameter_once() {
        let ids: std::collections::BTreeSet<_> = ENTRIES.iter().map(|e| &e.id).collect();
        assert_eq!(ids.len(), ENTRIES.len());
        let targets: std::collections::BTreeSet<_> = ENTRIES.iter().map(|e| e.target).collect();
        assert_eq!(targets.len(), ENTRIES.len());
        for e in ENTRIES.iter() {
            assert!((e.min..=e.max).contains(&e.default), "{}", e.id);
        }
    }
}
