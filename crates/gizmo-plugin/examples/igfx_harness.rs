//! Plays patches for the randomizer's training, through the plugin's own path:
//! as a preset sent to the operating system. See `zerosize_randomize::harness`.
//!
//! `SYNTH_FW_PATH` names the OS file. The waves are those the plugin has built in.

use std::path::PathBuf;

use gizmo_core::machine::Machine;
use gizmo_core::params::SOUNDS;
use gizmo_core::{os_image, wave_rom};
use gizmo_plugin::igfx;
use gizmo_plugin::igfx_map::{
    LAYERS, apply_igfx_params_scoped, extract_igfx_params, manifest_json,
};
use gizmo_plugin::patch::{Patch, Target};
use gizmo_plugin::resampler::{NATIVE_RATE, Resampler};
use zerosize_randomize::harness::{Player, Preset, run};

/// Id of the parameter for an oscillator's effect bus.
const FX_BUS: u8 = 20;

/// The training asks for levels in dBFS, for synths that come close to 0. The Fizmo is quiet: half of
/// its own presets peak under 0.05 with one key. This is 10 dB on the plugin's GAIN.
const GAIN: f32 = 3.162_277_7;

const NAME: &str = "RANDOM";

/// The instrument right after it has started.
fn boot() -> Machine {
    let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
    let path = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
    let file = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let flash = os_image::load(&file).expect("this is a Fizmo OS");
    let rom = wave_rom::synthesize(&flash).expect("this is Fizmo OS 1.10");
    let mut m = Machine::new(flash, rom);
    assert!(m.boot(), "the operating system starts");
    m
}

/// Where the operating system puts a dump together, and its last bytes: the sum and the end.
const RECEIVED: usize = 0x4DC0;
const TAIL: usize = 3;

struct Engine {
    started: Machine,
    /// The instrument with all of a dump but its tail, and that tail. MIDI takes a second for a
    /// dump. So this one is only sent once, and other presets take its place in the buffer.
    receiving: Machine,
    tail: Vec<u8>,
    plain: Patch,
    /// The values played last, and the instrument with them, before any note.
    loaded: Option<(Vec<f32>, Machine)>,
    playing: Machine,
    resampler: Resampler,
    rate: f64,
}

/// Lets the effect load and the sound settle.
fn settle(m: &mut Machine) {
    while !m.takes_effects() {
        m.skip(64);
    }
    m.skip(2205);
}

impl Engine {
    /// The way of the plugin, to compare with.
    fn send(&self, patch: &Patch) -> Machine {
        let mut m = self.started.clone();
        let dump = igfx::dump(&m, patch, true, NAME);
        m.midi(&dump.bytes);
        m.skip(igfx::ready_after(&dump));
        settle(&mut m);
        m
    }

    fn put(&self, patch: &Patch) -> Machine {
        let mut m = self.receiving.clone();
        let record = igfx::record(&self.started, patch, true);
        let data = [&[record.preset][..], &record.sounds].concat().concat();
        m.board.ram[RECEIVED..][..data.len()].copy_from_slice(&data);
        m.midi(&self.tail);
        m.skip(TAIL * 15 + 13_230);
        settle(&mut m);
        m
    }
}

impl Player for Engine {
    fn new(sample_rate: u32) -> Self {
        let started = boot();
        let mut plain = Patch::read(&started);
        igfx::clear(&mut plain);
        let rate = f64::from(sample_rate);
        let dump = igfx::dump(&started, &plain, true, NAME).bytes;
        let (most, tail) = dump.split_at(dump.len() - TAIL);
        let mut receiving = started.clone();
        receiving.midi(most);
        receiving.skip(most.len() * 15);
        Self {
            receiving,
            tail: tail.to_vec(),
            playing: started.clone(),
            started,
            plain,
            loaded: None,
            resampler: Resampler::new(NATIVE_RATE, rate),
            rate,
        }
    }

    fn load(&mut self, values: &[f32]) {
        if self.loaded.as_ref().is_none_or(|(v, _)| v != values) {
            let mut patch = self.plain.clone();
            apply_igfx_params_scoped(&mut patch, values, 0);
            let m = if std::env::var_os("IGFX_WHOLE_DUMP").is_some() {
                self.send(&patch)
            } else {
                self.put(&patch)
            };
            self.loaded = Some((values.to_vec(), m));
        }
        let (_, m) = self.loaded.as_ref().expect("just loaded");
        self.playing.clone_from(m);
        self.resampler = Resampler::new(NATIVE_RATE, self.rate);
    }

    fn note_on(&mut self, note: u8, velocity: u8) {
        self.playing.midi(&[0x90, note, velocity]);
    }

    fn note_off(&mut self, note: u8) {
        self.playing.midi(&[0x80, note, 0]);
    }

    fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            [*l, *r] = self
                .resampler
                .pull(|| self.playing.frame())
                .map(|x| x * GAIN);
        }
    }
}

/// The type a preset's name speaks of.
fn category(name: &str) -> &'static str {
    let name = name.to_lowercase();
    let known = [
        ("bass", "bass"),
        ("pad", "pad"),
        ("lead", "lead"),
        ("organ", "keys"),
        ("clav", "keys"),
        ("ep ", "keys"),
        ("stab", "synth"),
        ("analog", "synth"),
        ("drum", "percussion"),
        ("perc", "percussion"),
        ("arp", "sequence"),
        ("noise", "experimental"),
        ("cozmic", "ambient"),
    ];
    // A split has a sound of another kind on each side.
    let split = ["split", "spl", "zplit", "&"]
        .iter()
        .any(|s| name.contains(s));
    known
        .iter()
        .find(|(word, _)| !split && name.contains(word))
        .map_or("", |k| k.1)
}

/// The factory presets of the user's own OS file, as pairs of their sounds. Only parents for the
/// search, and never stored in the repository.
fn presets() -> Vec<Preset> {
    let started = boot();
    let mut found = vec![];
    for n in 0..64 {
        let mut m = started.clone();
        m.midi(&[0xC0, n]);
        m.skip(9000);
        let mut patch = Patch::read(&m);
        let record = m.record();
        for s in 0..SOUNDS {
            for (osc, bus) in (0..2).zip([record.bus(s); 2]) {
                if let Some(bus) = bus {
                    let (sound, id) = (s as u8, FX_BUS);
                    patch.set(Target::Osc { sound, osc, id }, i16::from(bus));
                }
            }
        }
        let playing: Vec<usize> = (0..SOUNDS).filter(|&s| patch.sounds[s].on).collect();
        let pairs = playing.iter().enumerate().flat_map(|(i, &a)| {
            let rest = playing[i + 1..].iter().map(move |&b| (a, Some(b)));
            std::iter::once((a, None)).chain(rest)
        });
        for (a, b) in pairs {
            let mut p = patch.clone();
            for (to, from) in [Some(a), b].into_iter().take(LAYERS).enumerate() {
                p.sounds[to] = patch.sounds[from.unwrap_or(a)].clone();
                p.sounds[to].on = from.is_some();
            }
            found.push(Preset {
                name: format!(
                    "{} {a}{}",
                    patch.name.trim(),
                    b.map_or(String::new(), |b| b.to_string())
                ),
                category: category(&patch.name).into(),
                values: extract_igfx_params(&p),
            });
        }
    }
    found
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    run::<Engine>(&manifest_json(), presets)
}
