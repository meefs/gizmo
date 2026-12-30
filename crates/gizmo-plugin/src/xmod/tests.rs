use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gizmo_core::params::preset;
use gizmo_core::settings::SETTINGS;
use gizmo_core::{os_image, wave_rom};
use nih_plug_egui::egui;
use zerosize_xmod::Address;
use zerosize_xmod::conformance::{Conformance, id_list};

use super::*;
use crate::editor::{Headless, Page};
use crate::engine::{self, CHUNK, Control, Shared, Status};
use crate::files::{Settings, Store};
use crate::params::GizmoParams;

const FORMAT: Format = Format {
    host_rate: 48_000.0,
    engine_rate: NATIVE_RATE,
    host_buffer: 128,
    engine_buffer: CHUNK,
};

const fn ms(n: usize) -> usize {
    n * 441 / 10
}

fn os() -> Option<PathBuf> {
    let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
    let path = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
    if !path.exists() {
        eprintln!("skipped: no firmware at {}", path.display());
        return None;
    }
    Some(path)
}

/// The instrument after its start, if there is an operating system.
fn boot() -> Option<Machine> {
    static BOOTED: OnceLock<Option<Machine>> = OnceLock::new();
    let boot = || {
        let flash = os_image::load(&std::fs::read(os()?).unwrap()).unwrap();
        let rom = wave_rom::synthesize(&flash).unwrap();
        let mut m = Machine::new(flash, rom);
        assert!(m.boot());
        Some(m)
    };
    BOOTED.get_or_init(boot).clone()
}

fn edit(m: &mut Machine, slot: usize, values: &[(u8, i16)]) {
    for &(id, value) in values {
        m.edit(slot / 2, slot % 2, id, value);
        m.skip(ms(12));
    }
}

fn turn_wave(m: &mut Machine, slot: usize, wave: usize) {
    m.aim_wave(slot / 2, slot % 2);
    m.skip(ms(30));
    // A knob that does not move says nothing.
    for wave in [2, wave] {
        m.turn_wave(wave);
        m.skip(ms(60));
    }
    assert_eq!(m.wave(slot / 2, slot % 2), wave);
}

/// A Transwave that moves by itself, through a resonant filter.
const VOWELS: usize = 21;

/// A preset with a voice of every oscillator on each key, in which every
/// modulator is at work.
fn everything() -> Option<Machine> {
    let mut m = boot()?;
    m.midi(&[0xC0, 0]);
    m.skip(ms(600));
    for sound in 0..4 {
        m.edit_preset(preset::enable(sound), 1);
        m.skip(ms(12));
    }
    for slot in 0..SLOTS {
        turn_wave(&mut m, slot, VOWELS);
        let ranges = [(1, 1), (6, 127), (7, 0), (8, 127), (9, 0)];
        let filter = [(30, 4), (32, 70), (33, 30), (41, 70), (42, 30)];
        // Env 1 and the LFO on the pitch, Env 2 on the filter, noise on the wave.
        let modulation = [(23, 1), (24, 1), (43, 1), (57, 3), (58, 2)];
        let lfo = [(126, 2), (127, 127), (128, 90), (129, 0), (133, 0)];
        for values in [&ranges[..], &filter, &modulation, &lfo] {
            edit(&mut m, slot, values);
        }
    }
    let line_in = SETTINGS.iter().find(|s| s.name == "Line Input").unwrap();
    assert!(m.set(line_in, 1, &mut |m, n| m.skip(n)));
    let controllers = ["SYS1", "SYS2", "SYS3", "SYS4"].map(|name| {
        let setting = SETTINGS.iter().find(|s| s.name == name).unwrap();
        m.setting(setting) as u8
    });
    for cc in controllers.into_iter().chain([1, 4, 64, 66]) {
        m.midi(&[0xB0, cc, 80]);
    }
    m.midi(&[0xD0, 80]);
    m.midi(&[0xE0, 0, 0x50]);
    m.skip(ms(600));
    Some(m)
}

fn key(m: &mut Machine, key: u8, on: bool) {
    m.midi(&[if on { 0x90 } else { 0x80 }, key, 100]);
}

#[test]
fn conforms_on_the_real_os() {
    let Some(base) = everything() else { return };
    // What the emulator alone plays.
    let mut plain = base.clone();
    let mut baseline = vec![[0.0; 2]; ms(300) / CHUNK * CHUNK];
    let blocks = baseline.len() / CHUNK;
    for (n, block) in baseline.chunks_mut(CHUNK).enumerate() {
        for (i, k) in [48, 55, 64].into_iter().enumerate() {
            if n == i * blocks / 12 {
                key(&mut plain, k, true);
            }
            if n == blocks * 2 / 3 {
                key(&mut plain, k, false);
            }
        }
        plain.render(block);
    }
    let new = move || {
        let mut synth = Patched::from(base.clone());
        synth.knobs = [0.5; 5];
        synth
    };
    Conformance::<Patched>::new(new, |m, k, on| key(m, k, on))
        .length(baseline.len(), CHUNK)
        .baseline(baseline)
        .ids(include_str!("ids.txt"))
        .check()
        .unwrap_or_else(|problems| panic!("\n{problems}"));
}

/// What conformance says about the names, without the OS.
#[test]
fn every_parameter_is_a_port_and_no_id_changes() {
    let ids = id_list::<Patched>();
    if let Some(path) = std::env::var_os("XMOD_WRITE_IDS") {
        std::fs::write(path, &ids).unwrap();
    }
    let ids: Vec<&str> = ids.lines().collect();
    // By line: Git on Windows may check the file out with other line ends.
    let kept: Vec<_> = include_str!("ids.txt").lines().collect();
    assert_eq!(ids, kept, "projects store the ids");
    for id in ports::inventory() {
        assert!(ids.contains(&id.as_str()), "{id} is no port");
    }
}

/// A sustained sawtooth of the first oscillator, half closed and without
/// effects or modulation, so that what moves comes from elsewhere.
fn saw() -> Option<Machine> {
    let mut m = boot()?;
    for sound in 0..4 {
        m.edit_preset(preset::enable(sound), i16::from(sound == 0));
        m.skip(ms(12));
    }
    turn_wave(&mut m, 0, 1);
    edit(&mut m, 1, &[(1, 0)]);
    let still = [(1, 1), (12, 0), (13, 0), (20, 5), (61, 0), (63, 0), (23, 0)];
    let dry = [(24, 0), (26, 0), (57, 0), (56, 0), (30, 3), (32, 45)];
    let open = [(34, 0), (35, 0), (41, 45), (43, 0), (44, 0), (112, 127)];
    let volume = [(111, 0), (118, 127)];
    for values in [&still[..], &dry, &open, &volume] {
        edit(&mut m, 0, values);
    }
    Some(m)
}

/// A synth without a worker: the test renders it.
struct Slot {
    seat: Seat,
    renderer: Renderer,
    synth: Patched,
    frame: u64,
}

impl Slot {
    fn new(studio: &Studio, machine: &Machine, saved: Option<&str>) -> Self {
        let seat = Seat::default();
        if let Some(saved) = saved {
            seat.set(saved.to_owned());
        }
        seat.prepare(|| studio.clone(), FORMAT);
        Self {
            seat,
            renderer: Renderer::default(),
            synth: machine.clone().into(),
            frame: 0,
        }
    }

    fn panel(&self) -> Panel {
        self.seat.panel().unwrap()
    }

    fn port(&self, port: &str) -> Address {
        Address {
            instance: self.panel().id(),
            port: port.to_owned(),
        }
    }

    fn save(&self) -> String {
        self.seat.map(String::clone)
    }

    fn key(&mut self, k: u8, on: bool) {
        key(&mut self.synth, k, on);
        self.renderer.midi([if on { 0x90 } else { 0x80 }, k, 100]);
    }

    fn block(&mut self) -> Vec<[f32; 2]> {
        self.renderer.follow(&self.seat);
        self.panel().tick();
        let [mut l, mut r] = [[0.0; CHUNK]; 2];
        self.renderer
            .render(&mut self.synth, self.frame, [&mut l, &mut r]);
        self.frame += CHUNK as u64;
        l.iter().zip(r).map(|(l, r)| [*l, r]).collect()
    }
}

/// Plays all of them in step and returns what each played.
fn run<const N: usize>(slots: &mut [Slot; N], frames: usize) -> [Vec<[f32; 2]>; N] {
    let mut out = [const { vec![] }; N];
    for _ in 0..frames / CHUNK {
        for (slot, out) in slots.iter_mut().zip(&mut out) {
            out.extend(slot.block());
        }
    }
    out
}

fn power(x: &[[f32; 2]]) -> f32 {
    x.iter().flatten().map(|x| x * x).sum::<f32>() / x.len() as f32
}

/// Share of the power in the highs, whatever the volume.
fn brightness(x: &[[f32; 2]]) -> f32 {
    let steps: Vec<_> = x
        .windows(4)
        .map(|w| [w[3][0] - w[0][0], w[3][1] - w[0][1]])
        .collect();
    power(&steps) / power(x)
}

/// Strength of the sine of `hz`.
fn tone(x: &[[f32; 2]], hz: f32) -> f32 {
    use std::f64::consts::TAU;
    let (len, mut re, mut im) = (x.len() as f64, 0.0, 0.0);
    for (i, x) in x.iter().enumerate() {
        let window = 0.5 - 0.5 * (TAU * i as f64 / len).cos();
        let turn = TAU * f64::from(hz) * i as f64 / NATIVE_RATE;
        re += window * f64::from(x[0] + x[1]) * turn.cos();
        im += window * f64::from(x[0] + x[1]) * turn.sin();
    }
    (re.hypot(im) / x.len() as f64) as f32
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let mean = |x: &[f32]| x.iter().sum::<f32>() / x.len() as f32;
    let (a0, b0) = (mean(a), mean(b));
    let sum = |f: fn(f32, f32) -> f32| {
        let pairs = a.iter().zip(b);
        pairs.map(|(a, b)| f(a - a0, b - b0)).sum::<f32>()
    };
    sum(|a, b| a * b) / (sum(|a, _| a * a) * sum(|_, b| b * b)).sqrt()
}

/// The filter of the second synth follows the LFO of the first, and goes on
/// doing so when the project is opened again.
#[test]
fn an_lfo_moves_the_filter_of_another_synth_and_the_project_remembers_it() {
    let (Some(mut from), Some(to)) = (everything(), saw()) else {
        return;
    };
    edit(&mut from, 0, &[(128, 50)]);
    from.skip(ms(100));
    // Two periods of the note, and an LFO that is slow against them.
    let window = 42 * CHUNK;
    // What the LFO does, and how bright the other synth is meanwhile.
    let listen = |slots: &mut [Slot; 2]| {
        slots[0].key(48, true);
        slots[1].key(36, true);
        run(slots, ms(400));
        let (mut lfo, mut bright) = (vec![], vec![]);
        for _ in 0..75 {
            let [_, heard] = run(slots, window);
            lfo.push(slots[0].synth.signals().slots[0].lfo);
            bright.push(brightness(&heard).ln());
        }
        (lfo, bright)
    };
    let range = |x: &[f32]| {
        let ends = x
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(*x), b.max(*x)));
        ends.1 - ends.0
    };
    let studio = Studio::loopback();
    let mut slots = [&from, &to].map(|m| Slot::new(&studio, m, None));
    let (lfo, bright) = listen(&mut slots);
    assert!(range(&lfo) > 1.0, "the LFO turns");
    let still = range(&bright);

    let studio = Studio::loopback();
    let mut slots = [&from, &to].map(|m| Slot::new(&studio, m, None));
    run(&mut slots, 2 * CHUNK);
    let route = (slots[0].port("s1o1.lfo"), slots[1].port("all.cutoff"));
    slots[1].panel().connect(route.0, route.1, 3.0).unwrap();
    let saved = [&slots[0], &slots[1]].map(Slot::save);
    let (lfo, bright) = listen(&mut slots);
    let (moved, follows) = (range(&bright), correlation(&lfo, &bright));
    println!("brightness moves by {still} alone and {moved} routed, correlation {follows}");
    assert!(moved > 4.0 * still && follows > 0.8);
    drop(slots);

    let studio = Studio::loopback();
    let mut slots =
        [(&from, &saved[0]), (&to, &saved[1])].map(|(m, s)| Slot::new(&studio, m, Some(s)));
    run(&mut slots, 2 * CHUNK);
    let (lfo, bright) = listen(&mut slots);
    let follows = correlation(&lfo, &bright);
    assert!(range(&bright) > 4.0 * still && follows > 0.8, "{follows}");
    assert_eq!([&slots[0], &slots[1]].map(Slot::save), saved);
}

/// An oscillator at audio rate on the pitch of another synth gives the
/// sidebands of frequency modulation, between the partials of the note.
#[test]
fn an_oscillator_modulates_the_frequency_of_another_synth() {
    let Some(machine) = saw() else { return };
    // 65.4 and 155.6 Hz.
    let (carrier, modulator) = (65.41, 155.56);
    let heard = |depth: Option<f32>| {
        let studio = Studio::loopback();
        let mut slots = [(); 2].map(|()| Slot::new(&studio, &machine, None));
        run(&mut slots, 2 * CHUNK);
        if let Some(depth) = depth {
            let route = (slots[0].port("s1o1.out"), slots[1].port("s1o1.pitch"));
            slots[1].panel().connect(route.0, route.1, depth).unwrap();
        }
        slots[0].key(51, true);
        slots[1].key(36, true);
        run(&mut slots, ms(300));
        let [_, x] = run(&mut slots, ms(1000));
        // The sideband below the third partial, against the fundamental.
        let side = [carrier + modulator, 2.0 * carrier + modulator].map(|hz| tone(&x, hz));
        (side[0] + side[1]) / tone(&x, carrier)
    };
    let (plain, routed) = (heard(None), heard(Some(48.0)));
    println!("sidebands {plain} alone, {routed} routed");
    assert!(routed > 0.05 && routed > 20.0 * plain);
}

/// Two synths that move each other and themselves with everything at once.
/// Once the routes are gone, both play as if there had been none.
#[test]
fn two_synths_in_a_loop_stay_within_limits_and_recover() {
    let Some(machine) = everything() else { return };
    let studio = Studio::loopback();
    let mut slots = [(); 2].map(|()| Slot::new(&studio, &machine, None));
    run(&mut slots, 2 * CHUNK);
    for (from, to) in [(0, 1), (1, 0), (0, 0), (1, 1)] {
        for (source, dest) in [
            ("xmod.audio", "all.pitch"),
            ("s1o1.out", "all.cutoff"),
            ("s2o1.env3", "all.resonance"),
            ("xmod.audio", "fx.insert"),
            ("s3o1.out", "all.level"),
            ("xmod.audio", "line_in"),
        ] {
            let mut dests = Dest::ALL.iter().filter_map(|d| ports::dest(*d).shared());
            let depth = dests.find(|d| d.id.0 == dest).unwrap().max_depth;
            let (a, b) = (slots[from].port(source), slots[to].port(dest));
            slots[to].panel().connect(a, b, depth).unwrap();
        }
    }
    for slot in &mut slots {
        for k in [36, 48, 55, 64] {
            slot.key(k, true);
        }
    }
    let loud = run(&mut slots, ms(3000));
    let peak = |x: &[[f32; 2]]| x.iter().flatten().fold(0.0f32, |a, x| a.max(x.abs()));
    for x in &loud {
        assert!(x.iter().flatten().all(|x| x.is_finite()));
        println!("peak in the loop {}", peak(x));
        assert!((0.01..8.0).contains(&peak(x)), "{}", peak(x));
    }
    for route in slots[0].panel().routes() {
        slots[0].panel().remove(route.id);
        slots[1].panel().remove(route.id);
    }
    for slot in &mut slots {
        for k in [36, 48, 55, 64] {
            slot.key(k, false);
        }
        for cc in [64, 66, 120] {
            slot.synth.midi(&[0xB0, cc, 0]);
        }
    }
    let rest = run(&mut slots, ms(8000));
    let mut alone = [Slot::new(&Studio::loopback(), &machine, None)];
    for cc in [64, 66, 120] {
        alone[0].synth.midi(&[0xB0, cc, 0]);
    }
    let [alone_rest] = run(&mut alone, ms(8000));
    alone[0].key(60, true);
    let [reference] = run(&mut alone, ms(700));
    for (slot, rest) in slots.iter_mut().zip(&rest) {
        let end = |x: &[[f32; 2]]| peak(&x[x.len() - ms(500)..]);
        assert!(end(rest) <= 2.0 * end(&alone_rest) + 1e-4, "{}", end(rest));
        slot.key(60, true);
    }
    for x in run(&mut slots, ms(700)) {
        let ratio = power(&x) / power(&reference);
        let colour = brightness(&x) / brightness(&reference);
        println!("after the loop: power {ratio}, brightness {colour}");
        assert!((0.4..2.5).contains(&ratio) && (0.4..2.5).contains(&colour));
    }
}

#[test]
fn undo_in_the_host_goes_back_and_a_new_audio_format_keeps_the_place() {
    let studio = Studio::loopback();
    let seat = Seat::default();
    let prepare = |host_rate: f64| {
        let format = Format {
            host_rate,
            ..FORMAT
        };
        seat.prepare(|| studio.clone(), format);
    };
    prepare(48_000.0);
    let save = || seat.map(String::clone);
    let port = |port: &str| Address {
        instance: seat.panel().unwrap().id(),
        port: port.to_owned(),
    };
    let (bare, id) = (save(), seat.panel().unwrap().id());
    let (from, to) = (port("s1o1.env3"), port("s2o2.pan"));
    seat.panel().unwrap().connect(from, to, 0.5).unwrap();
    let routed = save();
    prepare(96_000.0);
    assert_eq!((seat.panel().unwrap().id(), save()), (id, routed));
    seat.set(bare.clone());
    assert_eq!(save(), bare, "the host may save before it prepares again");
    prepare(96_000.0);
    assert_eq!((seat.panel().unwrap().id(), save()), (id, bare));
    // A damaged project still opens.
    seat.set("nonsense".to_owned());
    prepare(96_000.0);
    assert_eq!(seat.panel().unwrap().routes().len(), 0);
    let never = Seat::default();
    assert_eq!(never.map(String::clone), "", "it has never played");
}

#[test]
fn the_song_runs_on_between_two_messages_from_the_host() {
    let moment = Moment {
        frame: 1000,
        song: 48_000.0,
        playing: true,
        ..Moment::default()
    };
    let at = |moment: &Moment, frame| moment.clock(frame, 48_000.0).song;
    assert!((at(&moment, 1441) - 48_480.0).abs() < 1e-6);
    assert!((at(&moment, 559) - 47_520.0).abs() < 1e-6);
    let stopped = Moment {
        playing: false,
        ..moment
    };
    assert!((at(&stopped, 1441) - 48_000.0).abs() < 1e-6);
}

fn folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("gizmo-xmod-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

/// The worker takes the synth's place along when it starts the instrument again.
#[test]
fn every_instrument_that_the_worker_starts_gets_the_cables() {
    let Some(os) = os() else { return };
    let folder = folder("boot");
    let store = Store::at(folder.clone());
    store.import_os(&os).unwrap();
    let shared = Shared::new(store);
    shared.xmod.prepare(Studio::loopback, FORMAT);
    let panel = shared.xmod.panel().unwrap();
    let mut engine = engine::Engine::start(&shared, Settings::default());
    for tempo in [97.0, 98.0] {
        let start = Instant::now();
        while panel.clock() != Some((tempo as f32, true)) {
            assert!(start.elapsed() < Duration::from_secs(20), "{tempo}");
            if shared.status() == Status::Running {
                let _ = engine.moments.push(Moment {
                    tempo,
                    playing: true,
                    ..Moment::default()
                });
                for _ in 0..512 {
                    engine.pull();
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        shared.send(Control::Boot(Settings::default()));
    }
    drop(engine);
    let _ = std::fs::remove_dir_all(folder);
}

/// Both synths are on the page, also before there is an operating system.
#[test]
fn the_page_shows_the_synths_and_a_route() {
    let folder = folder("page");
    let shared = Shared::new(Store::at(folder));
    let studio = Studio::loopback();
    shared.xmod.prepare(|| studio.clone(), FORMAT);
    let other = Seat::default();
    other.prepare(|| studio.clone(), FORMAT);
    let [here, there] = [&shared.xmod, &other].map(|seat| seat.panel().unwrap());
    [&here, &there].into_iter().for_each(Panel::tick);
    let port = |panel: &Panel, port: &str| Address {
        instance: panel.id(),
        port: port.to_owned(),
    };
    let (from, to) = (port(&there, "s1o1.lfo"), port(&here, "all.cutoff"));
    here.connect(from, to, 2.0).unwrap();
    [&here, &there].into_iter().for_each(Panel::tick);
    let params = Arc::new(GizmoParams::new(Arc::clone(&shared)));
    let mut ui = Headless::new(params, shared);
    ui.show(Page::Xmod);
    let mut words = String::new();
    for _ in 0..3 {
        words.clear();
        for clipped in ui.frame(1.0, vec![]).shapes {
            collect(&clipped.shape, &mut words);
        }
    }
    for want in [here.name(), there.name(), "CUTOFF".into(), "LFO".into()] {
        let want: String = want.split_whitespace().collect();
        assert!(words.contains(&want), "{want} is not in {words}");
    }
}

fn collect(shape: &egui::Shape, words: &mut String) {
    match shape {
        egui::Shape::Text(text) => {
            // Spaced lettering is one text for each letter.
            words.extend(text.galley.text().split_whitespace());
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, words)),
        _ => {}
    }
}
