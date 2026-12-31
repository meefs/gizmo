//! Runs the whole plugin as a host does and counts memory requests on the
//! audio thread. Skipped without the operating system (`SYNTH_FW_PATH`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use gizmo_core::dac::AHEAD;
use gizmo_plugin::Gizmo;
use gizmo_plugin::engine::Status;
use gizmo_plugin::files::{Settings, Store};
use nih_plug::prelude::*;
use zerosize_xmod::{Address, Panel, Studio};

/// Counts what this thread asks for while `WATCH` is on.
struct Counting;

thread_local!(static STUDIO: Studio = Studio::loopback());

thread_local! {
    static WATCH: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    if WATCH.get() {
        COUNT.set(COUNT.get() + 1);
    }
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        count();
        // SAFETY: `p` came from `alloc` above with this layout.
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Host {
    events: VecDeque<NoteEvent<()>>,
    latency: Cell<u32>,
    transport: Transport,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            events: VecDeque::new(),
            latency: Cell::new(0),
            transport: Transport::new(48_000.0),
        }
    }
}

impl InitContext<Gizmo> for Host {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Clap
    }
    fn execute(&self, (): ()) {}
    fn set_latency_samples(&self, samples: u32) {
        self.latency.set(samples);
    }
    fn set_current_voice_capacity(&self, _: u32) {}
}

impl ProcessContext<Gizmo> for Host {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Clap
    }
    fn execute_background(&self, (): ()) {}
    fn execute_gui(&self, (): ()) {}
    fn transport(&self) -> &Transport {
        &self.transport
    }
    fn next_event(&mut self) -> Option<NoteEvent<()>> {
        self.events.pop_front()
    }
    fn send_event(&mut self, _: NoteEvent<()>) {}
    fn set_latency_samples(&self, samples: u32) {
        self.latency.set(samples);
    }
    fn set_current_voice_capacity(&self, _: u32) {}
}

const BLOCK: usize = 256;

fn block(gizmo: &mut Gizmo, host: &mut Host, audio: &mut [[f32; BLOCK]; 2]) {
    let mut buffer = Buffer::default();
    let [l, r] = audio;
    // SAFETY: the slices outlive the buffer and have BLOCK samples each.
    unsafe {
        buffer.set_slices(BLOCK, |s| {
            s.clear();
            s.extend([&mut l[..], &mut r[..]]);
        });
    }
    let mut aux = AuxiliaryBuffers {
        inputs: &mut [],
        outputs: &mut [],
    };
    WATCH.set(true);
    gizmo.process(&mut buffer, &mut aux, host);
    WATCH.set(false);
}

/// The plugin as a host has it after loading, or nothing without firmware.
fn start(name: &str, process_mode: ProcessMode) -> Option<(Gizmo, Host, PathBuf)> {
    start_at(name, process_mode, 48_000.0, Settings::default())
}

fn start_at(
    name: &str,
    process_mode: ProcessMode,
    sample_rate: f32,
    settings: Settings,
) -> Option<(Gizmo, Host, PathBuf)> {
    let private = concat!(env!("CARGO_MANIFEST_DIR"), "/../../private-os/os/fizmo.img");
    let os = std::env::var_os("SYNTH_FW_PATH").map_or(private.into(), PathBuf::from);
    if !os.exists() {
        eprintln!("skipped: no firmware at {}", os.display());
        return None;
    }
    let folder = std::env::temp_dir().join(format!("gizmo-host-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let store = Store::at(folder.clone());
    store.import_os(&os).unwrap();
    store.save_settings(&settings).unwrap();
    let mut gizmo = Gizmo::new(store, || STUDIO.with(Studio::clone));
    let mut host = Host::default();
    let config = BufferConfig {
        sample_rate,
        min_buffer_size: None,
        max_buffer_size: BLOCK as u32,
        process_mode,
    };
    // nih-plug's wrappers start the smoothers before they initialize a plugin.
    let gain = &gizmo.parameters().gain;
    gain.smoothed.reset(gain.value());
    assert!(gizmo.initialize(&Gizmo::AUDIO_IO_LAYOUTS[1], &config, &mut host));
    gizmo.reset();
    Some((gizmo, host, folder))
}

/// Some hosts work ahead and ask for several blocks at once, then for none.
#[test]
fn blocks_that_come_in_bursts_have_no_gaps() {
    let Some((mut gizmo, mut host, folder)) = start("bursts", ProcessMode::Realtime) else {
        return;
    };
    let shared = gizmo.shared();
    let ready = Instant::now();
    while shared.status() != Status::Running {
        assert!(ready.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut audio = [[0.0; BLOCK]; 2];
    let burst = 8;
    let time = Duration::from_secs_f64((BLOCK * burst) as f64 / 48_000.0);
    let start = Instant::now();
    for n in 0..40 {
        std::thread::sleep((start + time * n).saturating_duration_since(Instant::now()));
        for _ in 0..burst {
            block(&mut gizmo, &mut host, &mut audio);
        }
        if n == 4 {
            shared.underruns.store(0, Relaxed);
        }
    }
    // The system may hold the thread up now and then; without waiting for the
    // worker more than half of the samples would be missing.
    let missing = shared.underruns.load(Relaxed) as usize;
    let all = 35 * burst * BLOCK;
    println!("{missing} of {all} samples missing");
    assert!(missing < all / 50, "{missing} of {all}");
    assert_eq!(COUNT.get(), 0, "memory requests in process()");
    drop(gizmo);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_bounce_starts_on_time_and_never_allocates() {
    let Some((mut gizmo, mut host, folder)) = start("bounce", ProcessMode::Offline) else {
        return;
    };
    let mut audio = [[0.0; BLOCK]; 2];
    // A second of silence, then a note 100 samples into a block.
    let blocks = 48_000 / BLOCK;
    let mut quiet = 0.0_f32;
    for _ in 0..blocks {
        block(&mut gizmo, &mut host, &mut audio);
        quiet = audio.iter().flatten().fold(quiet, |p, x| p.max(x.abs()));
    }
    host.events.push_back(NoteEvent::NoteOn {
        timing: 100,
        voice_id: None,
        channel: 0,
        note: 60,
        velocity: 0.8,
    });
    let mut left = vec![];
    for _ in 0..blocks {
        block(&mut gizmo, &mut host, &mut audio);
        left.extend_from_slice(&audio[0]);
    }
    let loudest = left.iter().fold(0.0_f32, |p, x| p.max(x.abs()));
    let onset = left.iter().position(|x| x.abs() > quiet + 0.0005);
    let due = host.latency.get() as usize + 100;
    println!("latency {}, onset {onset:?}, peak {loudest}", due - 100);
    assert!(loudest > 0.01);
    let onset = onset.unwrap();
    // The instrument takes a few milliseconds to answer a note itself.
    assert!((due..due + 2_400).contains(&onset), "{onset}, due {due}");
    assert_eq!(COUNT.get(), 0, "memory requests in process()");
    drop(gizmo);
    let _ = std::fs::remove_dir_all(folder);
}

/// A bounce of one note, with the converter as `dac` says for each block.
fn bounce(
    name: &str,
    rate: f32,
    timing: u32,
    first: bool,
    dac: impl Fn(usize) -> bool,
) -> Option<(Vec<[f32; 2]>, usize)> {
    let settings = Settings {
        dac: first,
        ..Settings::default()
    };
    let (mut gizmo, mut host, folder) = start_at(name, ProcessMode::Offline, rate, settings)?;
    let shared = gizmo.shared();
    assert_eq!(shared.dac.load(Relaxed), first);
    let mut audio = [[0.0; BLOCK]; 2];
    let mut out = vec![];
    for n in 0..rate as usize * 5 / 4 / BLOCK {
        if n > 0 {
            shared.dac.store(dac(n), Relaxed);
        }
        if n == rate as usize / BLOCK {
            host.events.push_back(NoteEvent::NoteOn {
                timing,
                voice_id: None,
                channel: 0,
                note: 60,
                velocity: 0.8,
            });
        }
        block(&mut gizmo, &mut host, &mut audio);
        out.extend((0..BLOCK).map(|i| [audio[0][i], audio[1][i]]));
    }
    assert_eq!(COUNT.get(), 0, "memory requests in process()");
    drop(gizmo);
    let _ = std::fs::remove_dir_all(folder);
    Some((out, host.latency.get() as usize))
}

/// The converter adds its noise, but no delay beyond the reported one, whether it is
/// on from the start or switched on while the plugin plays.
#[test]
fn the_converter_keeps_the_latency_at_every_rate() {
    const TIMES: usize = 8;
    for rate in [44_100.0, 48_000.0, 96_000.0] {
        // The instrument answers up to a few milliseconds later, and never twice the same.
        let mut onsets = [0; 3];
        for i in 0..TIMES {
            // Notes go in at the start of a chunk of 32 samples, so they are spread over one.
            let timing = (i as f32 * 4.0 * rate / 44_100.0) as u32;
            let Some((off, latency)) = bounce("dac-off", rate, timing, false, |_| false) else {
                return;
            };
            let (on, same) = bounce("dac-on", rate, timing, true, |_| true).unwrap();
            let (live, _) = bounce("dac-live", rate, timing, false, |n| n > 40).unwrap();
            assert_eq!(latency, same);
            let from = rate as usize / BLOCK * BLOCK + latency;
            for (sum, x) in onsets.iter_mut().zip([&off, &on, &live]) {
                let onset = x[from..].iter().position(|x| x[0].abs() > 0.002);
                *sum += onset.expect("a note");
            }
            let quiet = |x: &[[f32; 2]]| {
                let x = &x[from / 2..from];
                let power: f32 = x.iter().map(|x| x[0] * x[0]).sum();
                10.0 * (2.0 * power / x.len() as f32).log10()
            };
            assert!((-99.0..-96.0).contains(&quiet(&on)), "{}", quiet(&on));
            assert!(quiet(&off) < -100.0);
        }
        let [off, on, live] = onsets.map(|sum| sum as f32 / TIMES as f32);
        println!("{rate}: onsets {off:.0} off, {on:.0} on, {live:.0} switched on");
        // Less than what the converter holds back; the rest is the instrument's own spread.
        let limit = AHEAD as f32 * 0.75 * rate / 44_100.0;
        assert!((off - on).abs() < limit && (off - live).abs() < limit);
    }
}

/// Sample of the first note, when `moved` with a route to it, and the reported latency.
fn first_note(moved: bool) -> Option<(usize, usize)> {
    let name = format!("wait-{moved}");
    let (mut from, mut from_host, from_folder) =
        start(&format!("{name}-from"), ProcessMode::Offline)?;
    let (mut to, mut to_host, to_folder) = start(&name, ProcessMode::Offline)?;
    let panels = [&from, &to].map(|gizmo| gizmo.shared().xmod.panel().unwrap());
    let own = to_host.latency.get();
    if moved {
        let port = |panel: &Panel, port: &str| Address {
            instance: panel.id(),
            port: port.to_owned(),
        };
        let (source, dest) = (
            port(&panels[0], "xmod.audio"),
            port(&panels[1], "all.level"),
        );
        panels[1].connect(source, dest, 0.0).unwrap();
    }
    let mut audio = [[0.0; BLOCK]; 2];
    let mut left = vec![];
    for n in 0..300 {
        for panel in &panels {
            panel.tick();
        }
        if n == 180 {
            to_host.events.push_back(NoteEvent::NoteOn {
                timing: 0,
                voice_id: None,
                channel: 0,
                note: 60,
                velocity: 0.8,
            });
        }
        block(&mut from, &mut from_host, &mut audio);
        block(&mut to, &mut to_host, &mut audio);
        left.extend_from_slice(&audio[0]);
    }
    assert_eq!(COUNT.get(), 0, "memory requests in process()");
    assert_eq!(from_host.latency.get(), own, "a source does not wait");
    drop((from, to));
    let _ = (
        std::fs::remove_dir_all(from_folder),
        std::fs::remove_dir_all(to_folder),
    );
    let from = 180 * BLOCK;
    let onset = left[from..]
        .iter()
        .position(|x| x.abs() > 0.002)
        .expect("a note");
    Some((onset, to_host.latency.get() as usize))
}

/// What modulates a synth arrives on time because its own notes are late, and the host knows.
#[test]
fn a_synth_with_a_route_to_it_waits() {
    let Some((onset, latency)) = first_note(false) else {
        return;
    };
    let (late, longer) = first_note(true).unwrap();
    println!("onset {onset}, latency {latency}; with a route {late} and {longer}");
    assert_eq!(longer - latency, (BLOCK + 192).next_multiple_of(64));
    // The instrument answers within a few milliseconds, and never twice the same.
    assert!(
        (late - onset).abs_diff(longer - latency) < 200,
        "{onset}, {late}"
    );
}
