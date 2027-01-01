//! Plays what RANDOM makes, to hear it: a WAV for each type, with a phrase that suits the type and
//! another sound for each repeat.
//!
//! `cargo run --release --example igfx_listen -- <folder> [sounds of each type] [seed]`
//!
//! `SYNTH_FW_PATH` names the OS file.

use std::path::{Path, PathBuf};

use gizmo_core::machine::Machine;
use gizmo_core::{os_image, wave_rom};
use gizmo_plugin::igfx;
use gizmo_plugin::patch::Patch;
use gizmo_plugin::resampler::{NATIVE_RATE, Resampler};
use zerosize_randomize::ui::IgfxUiState;
use zerosize_randomize::{IgfxCategory as Type, IgfxRng};

const RATE: u32 = 48_000;

/// 10 dB on the plugin's GAIN, as in the training.
const GAIN: f32 = 3.162_277_7;

/// When a key goes down, for how long, and which, in seconds.
type Note = (f32, f32, u8);

/// Keys one after the other, each held for `held` of its `step`.
fn line(keys: &[u8], step: f32, held: f32) -> Vec<Note> {
    let at = |(i, &key)| (i as f32 * step, step * held, key);
    keys.iter().enumerate().map(at).collect()
}

/// A phrase, and how long to listen.
fn phrase(kind: Type) -> (Vec<Note>, f32) {
    let chord = |at, held, keys: [u8; 4]| keys.map(|key| (at, held, key));
    match kind {
        Type::Synth | Type::Keys => {
            let first = chord(0.0, 0.35, [48, 58, 63, 67]);
            let second = chord(0.75, 1.1, [44, 60, 63, 67]);
            ([first, second].concat(), 2.9)
        }
        Type::Pad | Type::Ambient => (chord(0.0, 4.0, [48, 55, 63, 70]).to_vec(), 6.5),
        Type::Bass => (line(&[36, 36, 48, 36, 34, 34, 31, 31], 0.25, 0.7), 2.6),
        Type::Lead => (line(&[60, 63, 67, 70, 68, 67, 63], 0.4, 0.95), 3.6),
        Type::Sequence => {
            let keys = [48, 60, 55, 63, 48, 67, 60, 58].repeat(2);
            (line(&keys, 0.125, 0.5), 2.6)
        }
        Type::Kick | Type::Snare | Type::Hat | Type::Percussion => (line(&[60; 4], 0.45, 0.4), 2.1),
        Type::Cymbal => (line(&[60; 2], 1.4, 0.9), 3.4),
        Type::Sfx | Type::Experimental | Type::Atonal | Type::Weird => (vec![(0.0, 2.8, 60)], 4.0),
    }
}

fn play(
    started: &Machine,
    patch: &Patch,
    new: bool,
    (notes, seconds): (Vec<Note>, f32),
) -> Vec<f32> {
    let mut m = started.clone();
    let dump = igfx::dump(&m, patch, new, &patch.name);
    m.midi(&dump.bytes);
    m.skip(igfx::ready_after(&dump));
    while !m.takes_effects() {
        m.skip(64);
    }
    let at = |seconds: f32| (seconds * RATE as f32) as usize;
    let mut events: Vec<(usize, [u8; 3])> = notes
        .into_iter()
        .flat_map(|(on, held, key)| [(at(on + held), [0x80, key, 0]), (at(on), [0x90, key, 100])])
        .collect();
    events.sort_unstable();
    let mut events = events.into_iter().peekable();
    let mut resampler = Resampler::new(NATIVE_RATE, f64::from(RATE));
    let mut audio: Vec<f32> = (0..at(seconds))
        .flat_map(|t| {
            while let Some((_, message)) = events.next_if(|e| e.0 <= t) {
                m.midi(&message);
            }
            resampler.pull(|| m.frame()).map(|x| x * GAIN)
        })
        .collect();
    // Four loud keys at once are more than a WAV holds.
    let top = audio.iter().fold(0.9f32, |top, x| top.max(x.abs()));
    audio.iter_mut().for_each(|x| *x *= 0.9 / top);
    audio
}

fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let size = samples.len() as u32 * 2;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + size).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    file.extend([1u16, 2].map(u16::to_le_bytes).concat());
    file.extend([RATE, RATE * 4].map(u32::to_le_bytes).concat());
    file.extend([4u16, 16].map(u16::to_le_bytes).concat());
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    let word = |x: &f32| ((x.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes();
    file.extend(samples.iter().flat_map(word));
    std::fs::write(path, file)
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("a folder for the WAVs"));
    let sounds: usize = args.next().map_or(8, |n| n.parse().expect("a number"));
    let seed: u64 = args.next().map_or(1, |n| n.parse().expect("a number"));

    let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
    let path = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
    let flash = os_image::load(&std::fs::read(&path)?).expect("this is a Fizmo OS");
    let rom = wave_rom::synthesize(&flash).expect("this is Fizmo OS 1.10");
    let mut started = Machine::new(flash, rom);
    assert!(started.boot(), "the operating system starts");
    let now = Patch::read(&started);

    let mut state = IgfxUiState::new(igfx::load_model());
    state.rng = IgfxRng::new(seed);
    state.deck = state.model.new_deck(&mut state.rng);
    for (n, kind) in Type::ALL.into_iter().enumerate() {
        state.category = kind;
        let made: Vec<_> = (0..sounds)
            .map(|_| igfx::generate(&mut state, &now).expect("the amount is full"))
            .collect();
        let started = &started;
        let audio: Vec<f32> = std::thread::scope(|s| {
            let players: Vec<_> = made
                .iter()
                .map(|r| s.spawn(move || play(started, &r.patch, r.new, phrase(kind))))
                .collect();
            let done = players.into_iter().map(|p| p.join().expect("it plays"));
            done.flatten().collect()
        });
        write_wav(
            &folder.join(format!("{:02}-{}.wav", n + 1, kind.key())),
            &audio,
        )?;
        println!("{}", kind.label());
    }
    Ok(())
}
