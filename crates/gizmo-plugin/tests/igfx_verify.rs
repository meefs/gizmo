//! What has to hold for the network behind RANDOM. See `zerosize_randomize::checks`. Tests that play
//! are skipped without the operating system (`SYNTH_FW_PATH`).

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use gizmo_core::machine::Machine;
use gizmo_core::{os_image, wave_rom};
use gizmo_plugin::igfx::{self, MODEL_BYTES, load_model};
use gizmo_plugin::igfx_map::{ENTRIES, SCOPES, apply_igfx_params_scoped, extract_igfx_params};
use gizmo_plugin::patch::Patch;
use gizmo_plugin::resampler::{NATIVE_RATE, Resampler};
use zerosize_randomize::checks;

const PARITY: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../.igfx-factory/parity_vectors.json"
);

/// What half of the kicks have to reach, in dBFS over 200 ms.
const KICK_LOUD: f32 = -17.0;

/// The 10 dB that the training listens with, as the Fizmo is quieter than what the checks expect.
const GAIN: f32 = 3.162_277_7;

/// The instrument right after it has started, and an empty patch for it.
static STARTED: LazyLock<Option<(Machine, Patch)>> = LazyLock::new(|| {
    let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
    let path = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
    let Ok(file) = std::fs::read(&path) else {
        eprintln!("skipped: no firmware at {}", path.display());
        return None;
    };
    let flash = os_image::load(&file).expect("this is a Fizmo OS");
    let rom = wave_rom::synthesize(&flash).expect("this is Fizmo OS 1.10");
    let mut m = Machine::new(flash, rom);
    assert!(m.boot(), "the operating system starts");
    let mut plain = Patch::read(&m);
    igfx::clear(&mut plain);
    Some((m, plain))
});

/// `seconds` of a held note on the real engine, mono at 48 kHz.
fn play(values: &[f32], note: u8, seconds: f32) -> Vec<f32> {
    let (started, plain) = STARTED.as_ref().expect("looked at before");
    let mut patch = plain.clone();
    apply_igfx_params_scoped(&mut patch, values, 0);
    let mut m = started.clone();
    let dump = igfx::dump(&m, &patch, true, "RANDOM");
    m.midi(&dump.bytes);
    m.skip(igfx::ready_after(&dump));
    while !m.takes_effects() {
        m.skip(64);
    }
    m.midi(&[0x90, note, 110]);
    let mut resampler = Resampler::new(NATIVE_RATE, 48_000.0);
    (0..(seconds * 48_000.0) as usize)
        .map(|_| {
            let [l, r] = resampler.pull(|| m.frame());
            0.5 * GAIN * (l + r)
        })
        .collect()
}

/// The parameters of any patch that is in range.
fn some_values() -> Vec<f32> {
    let model = load_model();
    let kind = zerosize_randomize::IgfxCategory::Synth;
    model.generate(kind, &mut zerosize_randomize::IgfxRng::new(11))
}

#[test]
fn the_model_fits_the_plugin() {
    checks::fits_the_plugin(&load_model(), MODEL_BYTES, ENTRIES.len());
}

#[test]
fn a_scope_changes_nothing_outside_it() {
    checks::scopes_are_separate(&load_model(), &some_values(), SCOPES.len());
}

#[test]
fn amount_zero_changes_nothing() {
    checks::amount_zero_changes_nothing(&load_model(), &some_values());
}

#[test]
fn what_is_generated_goes_into_a_patch_and_out_again() {
    let Some((_, plain)) = &*STARTED else { return };
    let values = some_values();
    let mut patch = plain.clone();
    apply_igfx_params_scoped(&mut patch, &values, 0);
    assert_eq!(extract_igfx_params(&patch), values);
}

#[test]
fn every_category_makes_sound() {
    if STARTED.is_some() {
        checks::every_category_makes_sound(&load_model(), play);
    }
}

#[test]
fn nothing_sounds_on_under_a_held_kick() {
    if STARTED.is_some() {
        checks::nothing_sounds_on_under_a_kick(&load_model(), play);
    }
}

#[test]
fn kicks_hit_hard() {
    if STARTED.is_some() {
        checks::kicks_hit_hard(&load_model(), KICK_LOUD, play);
    }
}

#[test]
fn a_bass_is_still_a_bass_from_the_middle_of_the_keyboard() {
    if STARTED.is_some() {
        checks::basses_are_deep_on_c4(&load_model(), play);
    }
}

#[test]
fn pitched_sounds_play_the_note_that_was_pressed() {
    checks::pitched_sounds_are_in_tune(&load_model(), &some_values());
}

#[test]
fn rust_and_python_agree() {
    checks::agrees_with_the_training(&load_model(), Path::new(PARITY));
}
