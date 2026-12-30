//! The sockets for modulation from other synths, on the real OS.
//!
//! They need the owner's own firmware file and pass vacuously without it.

use std::path::PathBuf;
use std::sync::OnceLock;

use gizmo_core::machine::{Machine, SAMPLE_RATE};
use gizmo_core::params::preset;
use gizmo_core::patchbay::{Patchbay, SLOTS, SOCKETS, Socket};
use gizmo_core::{os_image, wave_rom};

const BLOCK: usize = 32;

const fn ms(n: usize) -> usize {
    n * SAMPLE_RATE as usize / 1000
}

fn boot() -> Option<Machine> {
    static BOOTED: OnceLock<Option<Machine>> = OnceLock::new();
    let boot = || {
        let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
        let path = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
        let Ok(file) = std::fs::read(&path) else {
            eprintln!("skipped: no firmware at {}", path.display());
            return None;
        };
        let flash = os_image::load(&file).expect("the firmware file should be readable");
        let rom = wave_rom::synthesize(&flash).expect("a wave directory");
        let mut m = Machine::new(flash, rom);
        assert!(m.boot(), "the panel never showed a preset");
        Some(m)
    };
    BOOTED.get_or_init(boot).clone()
}

fn edit(m: &mut Machine, slot: usize, id: u8, value: i16) {
    m.edit(slot / 2, slot % 2, id, value);
    m.skip(ms(12));
}

/// Leaves only the first oscillator of the first sound, with its filter open.
fn alone(m: &mut Machine, wave: usize) {
    for s in 1..4 {
        m.edit_preset(preset::enable(s), 0);
        m.skip(ms(12));
    }
    m.edit_preset(preset::enable(0), 1);
    m.aim_wave(0, 0);
    m.skip(ms(30));
    m.turn_wave(wave);
    m.skip(ms(60));
    // Second oscillator off, dry, no vibrato, no modulation, full sustain.
    edit(m, 1, 1, 0);
    let plain = [
        (1, 1),
        (12, 0),
        (13, 0),
        (20, 5),
        (61, 0),
        (63, 0),
        (23, 0),
        (24, 0),
        (26, 0),
        (57, 0),
        (56, 0),
        (30, 0),
        (32, 127),
        (34, 0),
        (35, 0),
        (41, 127),
        (43, 0),
        (44, 0),
        (111, 0),
        (112, 127),
        (118, 127),
    ];
    for (id, value) in plain {
        edit(m, 0, id, value);
    }
}

/// Plays on with `signal` in all of `cables`.
fn play(
    m: &mut Machine,
    frames: usize,
    cables: &[(Socket, usize)],
    signal: impl Fn(usize) -> f32,
) -> (Vec<[f32; 2]>, Patchbay) {
    let mut patch = Patchbay::default();
    patch.reserve(BLOCK);
    patch.listen = true;
    let mut out = vec![[0.0; 2]; frames];
    for (n, block) in out.chunks_mut(BLOCK).enumerate() {
        for &(socket, slot) in cables {
            let cable = patch.cable(socket, slot);
            cable.plugged = true;
            for (i, x) in cable.signal.iter_mut().enumerate() {
                *x = signal(n * BLOCK + i);
            }
        }
        m.render_patched(block, &mut patch);
    }
    (out, patch)
}

/// What a copy of `m` plays, once a cable has brought `x` for a while.
fn hear(m: &Machine, socket: Socket, x: f32) -> Vec<[f32; 2]> {
    let (mut out, _) = play(&mut m.clone(), ms(600), &[(socket, 0)], |_| x);
    out.split_off(ms(300))
}

/// The same at the output of the sound chip, where no effect adds to it.
fn chip(m: &Machine, socket: Socket, x: f32) -> Vec<[f32; 2]> {
    let mut m = m.clone();
    let blocks = (0..ms(600) / BLOCK).flat_map(|_| {
        let (_, patch) = play(&mut m, BLOCK, &[(socket, 0)], |_| x);
        patch.played[0].clone()
    });
    blocks.skip(ms(300)).map(|x| [x; 2]).collect()
}

fn power(x: &[[f32; 2]]) -> f32 {
    x.iter().flatten().map(|x| x * x).sum::<f32>() / x.len() as f32
}

/// Strength of the sine of `hz`.
fn tone(x: &[[f32; 2]], hz: f32) -> f32 {
    use std::f64::consts::TAU;
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (i, x) in x.iter().enumerate() {
        let window = 0.5 - 0.5 * (TAU * i as f64 / x.len() as f64).cos();
        let turn = TAU * f64::from(hz) * i as f64 / f64::from(SAMPLE_RATE);
        let mid = window * f64::from(x[0] + x[1]);
        re += mid * turn.cos();
        im += mid * turn.sin();
    }
    (re.hypot(im) / x.len() as f64) as f32
}

/// Pitch of the strongest partial near one of `candidates`.
fn loudest(x: &[[f32; 2]], candidates: &[f32]) -> f32 {
    let at = |hz: &f32| tone(x, *hz);
    let best = |a: &&f32, b: &&f32| at(a).total_cmp(&at(b));
    *candidates.iter().max_by(best).expect("some")
}

const SINE: usize = 42;
const SAW: usize = 1;
const FOUR_POLES: i16 = 3;

fn note(m: &mut Machine, key: u8) {
    m.midi(&[0x90, key, 100]);
    m.skip(ms(250));
}

#[test]
fn an_empty_patchbay_changes_no_bit() {
    let Some(mut plain) = boot() else { return };
    for preset in [0, 23, 46] {
        plain.midi(&[0xC0, preset]);
        plain.skip(ms(500));
        for key in [40, 52, 67] {
            plain.midi(&[0x90, key, 100]);
        }
        let mut patched = plain.clone();
        let mut want = vec![[0.0; 2]; ms(1500)];
        want.chunks_mut(BLOCK).for_each(|b| plain.render(b));
        let (got, patch) = play(&mut patched, ms(1500), &[], |_| 0.0);
        assert!(got == want, "preset {preset}");
        assert!(plain.board.ram == patched.board.ram);
        assert!(patch.played.iter().flatten().any(|x| *x != 0.0));
        for key in [40, 52, 67] {
            plain.midi(&[0x80, key, 0]);
        }
        plain.skip(ms(300));
    }
}

#[test]
fn every_socket_moves_what_it_says() {
    let Some(mut m) = boot() else { return };
    assert!(m.knows_voices());
    alone(&mut m, SINE);
    edit(&mut m, 0, 12, -12);
    note(&mut m, 60);
    let still = hear(&m, Socket::Level, 0.0);
    let all: Vec<_> = (200..4800).map(|i| i as f32 / 2.0).collect();
    let f = loudest(&still, &all);
    let cents = |hz: f32, c: i32| hz * (c as f32 / 1200.0).exp2();
    let around = |hz: f32| (-40..=40).map(|c| cents(hz, c)).collect::<Vec<_>>();
    for semitones in [12.0, 7.0, -12.0] {
        let want = f * (semitones / 12.0f32).exp2();
        let got = loudest(&hear(&m, Socket::Pitch, semitones), &around(want));
        assert!(
            (got / want).log2().abs() * 1200.0 < 4.0,
            "{f} by {semitones}: {got}"
        );
    }
    // At the chip: the effect is not linear, and it leaks to the other side.
    let voice = |x: f32| {
        let (_, patch) = play(&mut m.clone(), BLOCK, &[(Socket::Level, 0)], |_| x);
        patch.played[0].clone()
    };
    let level = |x: f32| voice(x)[9] / voice(0.0)[9];
    assert!((level(0.5) - 1.5).abs() < 1e-3, "{}", level(0.5));
    assert!((level(-0.5) - 0.5).abs() < 1e-3, "{}", level(-0.5));
    assert_eq!(level(-1.0), 0.0);
    let sides = |x: &[[f32; 2]]| [0, 1].map(|c| x.iter().map(|x| x[c] * x[c]).sum::<f32>());
    let [left, right] = sides(&hear(&m, Socket::Pan, 1.0));
    assert!(left < right / 4.0, "{left} {right}");
    let [left, right] = sides(&hear(&m, Socket::Pan, -1.0));
    assert!(right < left / 4.0, "{left} {right}");
}

#[test]
fn both_corners_open_and_close() {
    let Some(mut m) = boot() else { return };
    // Three poles on one corner and one on the other, all low-pass, half open.
    alone(&mut m, SAW);
    for (id, v) in [(30, FOUR_POLES), (32, 45), (41, 45)] {
        edit(&mut m, 0, id, v);
    }
    note(&mut m, 36);
    let still = chip(&m, Socket::Level, 0.0);
    // Share of the power above about 2 kHz.
    let bright = |x: &[[f32; 2]]| {
        let steps: Vec<_> = x
            .windows(4)
            .map(|w| [w[3][0] - w[0][0], w[3][1] - w[0][1]])
            .collect();
        power(&steps) / power(x)
    };
    for socket in [Socket::Cutoff1, Socket::Cutoff2] {
        let [closed, open] = [-2.0, 2.0].map(|x| bright(&chip(&m, socket, x)) / bright(&still));
        assert!(closed < 0.7 && open > 1.1, "{socket:?}: {closed} {open}");
    }
}

#[test]
fn a_transwave_moves_by_whole_frames_and_stays_in_the_wave() {
    let Some(mut m) = boot() else { return };
    // VOWELS
    alone(&mut m, 21);
    note(&mut m, 48);
    let spectrum = |x: &[[f32; 2]]| {
        let all: Vec<f32> = (1..24).map(|n| tone(x, 130.81 * n as f32)).collect();
        let sum = all.iter().sum::<f32>();
        all.into_iter().map(|x| x / sum).collect::<Vec<_>>()
    };
    let at = |by: f32| {
        let mut m = m.clone();
        m.skip(ms(112));
        let (x, _) = play(&mut m, ms(400), &[(Socket::Wave, 0)], |_| by);
        spectrum(&x)
    };
    let far = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>();
    let still = at(0.0);
    assert!(far(&at(0.5), &still) > 0.2, "{}", far(&at(0.5), &still));
    // The knob moves the wave the same way.
    let mut turned = m.clone();
    // It starts to count in its middle.
    edit(&mut turned, 0, 56, 127);
    turned.skip(ms(100));
    let knob = spectrum(&play(&mut turned, ms(400), &[], |_| 0.0).0);
    let same = at(63.0 / 127.0);
    assert!(far(&same, &knob) < 0.1, "{}", far(&same, &knob));
    assert!(far(&at(9.0), &at(1.0)) < 0.01, "stops at the last frame");
}

#[test]
fn envelopes_and_lfos_are_those_of_their_oscillator() {
    let Some(mut m) = boot() else { return };
    m.midi(&[0xC0, 0]);
    m.skip(ms(600));
    let sustain = |slot: usize, env: usize| (24 + 4 * (3 * slot + env)) as i16;
    for s in 0..4 {
        m.edit_preset(preset::enable(s), 1);
        m.skip(ms(12));
    }
    for slot in 0..SLOTS {
        // The firmware only runs what something listens to.
        let limits = [
            (23, 1),
            (24, 1),
            (43, 1),
            (57, 3),
            (1, 1),
            (7, 0),
            (6, 127),
            (9, 0),
            (8, 127),
        ];
        let lfo = [
            (126, 2),
            (127, 127),
            (128, 70),
            (129, 0),
            (131, 0),
            (133, 0),
            (136, 0),
        ];
        for (id, v) in limits.into_iter().chain(lfo) {
            edit(&mut m, slot, id, v);
        }
        for (env, at) in [78, 94, 110].into_iter().enumerate() {
            let v = sustain(slot, env);
            let flat = [
                (1, 0),
                (2, v),
                (3, 0),
                (4, v),
                (5, 0),
                (6, v),
                (7, 0),
                (8, v),
                (10, 0),
                (13, 0),
            ];
            for (n, v) in flat {
                edit(&mut m, slot, at + n, v);
            }
        }
    }
    assert_eq!(
        m.signals().slots,
        [Default::default(); SLOTS],
        "no voice plays"
    );
    edit(&mut m, 5, 128, 85);
    m.midi(&[0x90, 60, 100]);
    m.skip(ms(1500));
    let still = m.signals();
    for (slot, s) in still.slots.iter().enumerate() {
        for (env, x) in s.envelopes.iter().enumerate() {
            let want = f32::from(sustain(slot, env)) / 127.0;
            assert!(
                (x - want).abs() < 0.015,
                "slot {slot} env {env}: {x}, not {want}"
            );
        }
    }
    let mut turns = [0; SLOTS];
    let mut last = m.signals();
    let mut top = [0.0f32; SLOTS];
    for _ in 0..1000 {
        m.skip(ms(5));
        let now = m.signals();
        for s in 0..SLOTS {
            turns[s] += usize::from(last.slots[s].lfo < 0.0 && now.slots[s].lfo >= 0.0);
            top[s] = top[s].max(now.slots[s].lfo.abs());
        }
        last = now;
    }
    assert!(turns[0] > 4, "{turns:?}");
    for s in 0..SLOTS {
        if s == 5 {
            assert!(turns[s] > turns[0] + 2, "{turns:?}");
        } else {
            assert!(turns[s].abs_diff(turns[0]) <= 1, "{turns:?}");
        }
    }
    assert!(top.iter().all(|x| *x > 0.8), "{top:?}");
    m.midi(&[0x80, 60, 0]);
    m.skip(ms(4000));
    assert_eq!(
        m.signals().slots,
        [Default::default(); SLOTS],
        "nothing plays any more"
    );
}

#[test]
fn controllers_are_what_was_sent() {
    let Some(mut m) = boot() else { return };
    note(&mut m, 60);
    for (cc, value) in [(1, 77), (4, 33), (64, 127), (66, 127)] {
        m.midi(&[0xB0, cc, value]);
    }
    m.midi(&[0xD0, 55]);
    m.midi(&[0xE0, 0, 0x60]);
    m.skip(ms(100));
    let c = m.signals().controllers;
    let seven = |x: f32| (x * 127.0).round() as u8;
    assert_eq!(
        [c.wheel, c.pedal, c.sustain, c.sostenuto, c.pressure].map(seven),
        [77, 33, 127, 127, 55]
    );
    assert!((c.bend - 0.5).abs() < 0.02, "{}", c.bend);
}

/// Everything at once, at audio rate and to the stops, with resonant filters.
#[test]
fn a_storm_stays_within_limits_and_leaves_no_trace() {
    let Some(mut m) = boot() else { return };
    alone(&mut m, 21);
    for (id, v) in [(30, 4), (32, 90), (41, 90), (33, 46), (42, 46)] {
        edit(&mut m, 0, id, v);
    }
    let edited = |m: &Machine| m.board.ram[0x2A380..0x2AB50].to_vec();
    let before = edited(&m);
    let all: Vec<_> = [
        Socket::Pitch,
        Socket::Wave,
        Socket::Cutoff1,
        Socket::Cutoff2,
        Socket::Resonance,
        Socket::Level,
        Socket::Pan,
    ]
    .into_iter()
    .map(|s| (s, 0))
    .collect();
    assert_eq!(all.len(), SOCKETS);
    for (n, most) in [1.0, 10.0, 60.0].into_iter().enumerate() {
        note(&mut m, 48 + n as u8);
        let mut seed = 1u32;
        let noise: Vec<f32> = (0..ms(1000))
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / 8_388_608.0 - 1.0
            })
            .collect();
        let (x, _) = play(&mut m, noise.len(), &all, |i| {
            most * noise.get(i).unwrap_or(&0.0)
        });
        assert!(x.iter().flatten().all(|x| x.is_finite() && x.abs() <= 1.0));
        m.midi(&[0x80, 48 + n as u8, 0]);
    }
    m.skip(ms(5000));
    assert_eq!(edited(&m), before, "no offset gets into the edit buffer");
    let (quiet, _) = play(&mut m, ms(200), &[], |_| 0.0);
    assert!(power(&quiet).sqrt() < 1e-4, "{}", power(&quiet).sqrt());
    note(&mut m, 60);
    let (x, _) = play(&mut m, ms(300), &[], |_| 0.0);
    assert!(power(&x) > 1e-7, "and it plays on");
}
