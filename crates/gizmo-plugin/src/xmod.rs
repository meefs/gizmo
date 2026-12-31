//! XMOD: modulation between all synths that run on this computer.
//!
//! [`Patched`] tells the others what there is to connect, and brings their
//! signals to the emulated chips. [`Seat`] is the synth's place in the studio:
//! it is saved with the project and has the page.
//!
//! Nothing here writes to the firmware's memory, to a register or to a preset.

mod ports;

use std::borrow::{Borrow, BorrowMut};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crossbeam_queue::ArrayQueue;
use gizmo_core::machine::Machine;
use gizmo_core::patchbay::{Cable, Patchbay, SLOTS, Signals, Socket};
use nih_plug::params::persist::PersistentField;
use nih_plug::prelude::{Transport, nih_log};
use nih_plug_egui::egui::{Rect, Ui};
use zerosize_xmod::{
    Clock, DestInfo, Engine, Format, ModBlock, Modulate, Note, Panel, Ports, Share, SourceInfo,
    Studio, SynthInfo, Wait,
};
use zerosize_xmod_ui::Xmod;

use ports::{Controller, End, Signal, Tap};
pub use ports::{Dest, Source};

use crate::params::REST;
use crate::resampler::NATIVE_RATE;

const INFO: SynthInfo = SynthInfo {
    name: "GIZMO",
    version: env!("CARGO_PKG_VERSION"),
};

/// The instrument with the signals that go to and come from other synths.
pub struct Patched {
    machine: Machine,
    patch: Patchbay,
    /// The five FIZMO knobs, from 0 to 1.
    pub knobs: [f32; 5],
    /// MIDI volume, from 0 to 1.
    pub volume: f32,
    /// What comes in at the line input during the next block. The rest of the
    /// block is silent if this is shorter.
    pub input: Vec<[f32; 2]>,
    audio: Vec<[f32; 2]>,
    /// One value for the whole block.
    held: Vec<f32>,
}

impl Deref for Patched {
    type Target = Machine;

    fn deref(&self) -> &Machine {
        &self.machine
    }
}

impl DerefMut for Patched {
    fn deref_mut(&mut self) -> &mut Machine {
        &mut self.machine
    }
}

impl Borrow<Machine> for Patched {
    fn borrow(&self) -> &Machine {
        self
    }
}

impl BorrowMut<Machine> for Patched {
    fn borrow_mut(&mut self) -> &mut Machine {
        self
    }
}

impl From<Machine> for Patched {
    fn from(machine: Machine) -> Self {
        let rest = |n: usize| f32::from(REST[n]) / 127.0;
        Self {
            machine,
            patch: Patchbay::default(),
            knobs: std::array::from_fn(rest),
            volume: rest(7),
            input: vec![],
            audio: vec![],
            held: vec![],
        }
    }
}

impl Patched {
    /// Renders one block, through the plain path unless there are cables.
    fn play(&mut self, [left, right]: [&mut [f32]; 2], cables: bool) {
        self.input.resize(left.len(), [0.0; 2]);
        self.audio.clone_from(&self.input);
        self.input.clear();
        if cables {
            self.machine
                .render_patched(&mut self.audio, &mut self.patch);
        } else {
            self.machine.render(&mut self.audio);
        }
        for ((l, r), x) in left.iter_mut().zip(right).zip(&self.audio) {
            [*l, *r] = *x;
        }
    }

    /// Plugs `offsets` into every socket that `end` stands for.
    fn plug(&mut self, end: End, offsets: &[f32]) {
        let add = |cable: &mut Cable| {
            if cable.plugged {
                for (y, x) in cable.signal.iter_mut().zip(offsets) {
                    *y += x;
                }
            } else {
                cable.signal[..offsets.len()].copy_from_slice(offsets);
                cable.plugged = true;
            }
        };
        let mut all = |socket| (0..SLOTS).for_each(|slot| add(self.patch.cable(socket, slot)));
        match end {
            End::Oscillator(socket, slot) => add(self.patch.cable(socket, slot)),
            End::All(socket) => all(socket),
            End::AllCutoffs => {
                all(Socket::Cutoff1);
                all(Socket::Cutoff2);
            }
            End::Bus(n) => add(&mut self.patch.busses[n]),
            End::LineIn => add(&mut self.patch.line_in),
            End::Nowhere => {}
        }
    }

    fn value(&self, tap: Tap, signals: &Signals) -> f32 {
        let c = &signals.controllers;
        match tap {
            Tap::Oscillator(signal, slot) => {
                let of = &signals.slots[slot];
                match signal {
                    Signal::Lfo => of.lfo,
                    Signal::Env(n) => of.envelopes[n],
                    Signal::Noise => of.noise,
                    Signal::SmoothNoise => of.smooth_noise,
                    Signal::Out => 0.0,
                }
            }
            Tap::Controller(controller) => match controller {
                Controller::Knob(n) => self.knobs[n],
                Controller::Volume => self.volume,
                Controller::Wheel => c.wheel,
                Controller::Pressure => c.pressure,
                Controller::Bend => c.bend,
                Controller::Pedal => c.pedal,
                Controller::Sustain => c.sustain,
                Controller::Sostenuto => c.sostenuto,
                Controller::System(n) => c.system[n],
            },
        }
    }
}

impl Modulate for Patched {
    type Source = Source;
    type Dest = Dest;

    fn source(source: Source) -> Share<SourceInfo> {
        ports::source(source)
    }

    fn dest(dest: Dest) -> Share<DestInfo> {
        ports::dest(dest)
    }

    fn inventory(&self) -> Vec<String> {
        ports::inventory()
    }

    fn render(&mut self, block: &mut ModBlock<'_, Self>, out: [&mut [f32]; 2]) {
        let frames = block.frames();
        // Allocates for the first block only.
        if self.patch.line_in.signal.len() < frames {
            self.patch.reserve(frames);
            self.held.resize(frames, 0.0);
        }
        self.patch.unplug();
        let mut plugged = false;
        for dest in Dest::ALL {
            if let Some(offsets) = block.audio(*dest, None) {
                self.plug(ports::end(*dest), offsets);
                plugged = true;
            }
        }
        let wanted = |s: &&Source| block.wanted(**s);
        let hears = |s: &Source| matches!(ports::tap(*s), Tap::Oscillator(Signal::Out, _));
        self.patch.listen = Source::ALL.iter().filter(wanted).any(hears);
        let any_wanted = Source::ALL.iter().any(|s| block.wanted(*s));
        self.play(out, plugged || self.patch.listen);
        if !any_wanted {
            return;
        }
        let signals = self.machine.signals();
        for source in Source::ALL.iter().copied() {
            if !block.wanted(source) {
                continue;
            }
            // The voices are already one signal, so there is no voice to name.
            if let Tap::Oscillator(Signal::Out, slot) = ports::tap(source) {
                block.tap(source, None, 0, &self.patch.played[slot][..frames]);
            } else {
                let value = self.value(ports::tap(source), &signals);
                self.held.fill(value);
                block.tap(source, None, 0, &self.held[..frames]);
            }
        }
    }
}

/// Where the song is at one moment of the synth's input, and the macros.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    /// The native frame that the synth renders for it.
    pub frame: u64,
    /// Song position in host frames.
    song: f64,
    playing: bool,
    tempo: f64,
    macros: [f32; 4],
    /// The host bounces: then it waits for everybody.
    offline: bool,
}

impl Default for Moment {
    fn default() -> Self {
        Self {
            frame: 0,
            song: 0.0,
            playing: false,
            tempo: 120.0,
            macros: [0.0; 4],
            offline: false,
        }
    }
}

impl Moment {
    /// `frame` is what the synth renders for the start of this buffer.
    #[must_use]
    pub fn new(frame: u64, transport: &Transport, macros: [f32; 4], offline: bool) -> Self {
        let song = transport.pos_samples().filter(|_| transport.playing);
        Self {
            frame,
            song: song.unwrap_or(0) as f64,
            playing: song.is_some(),
            tempo: transport.tempo.unwrap_or(120.0),
            macros,
            offline,
        }
    }

    /// The clock at native frame `frame`, which may be before the moment.
    fn clock(&self, frame: u64, host_rate: f64) -> Clock {
        let since = frame as f64 - self.frame as f64;
        let passed = since * host_rate / NATIVE_RATE;
        Clock {
            song: self.song + if self.playing { passed } else { 0.0 },
            playing: self.playing,
            tempo: self.tempo,
        }
    }
}

/// What the worker needs to take part. It comes from the thread that prepares the plugin.
pub enum Wiring {
    Join(Box<Engine<Patched>>),
    Format(Format),
}

/// Renders for the worker, connected once there is something to connect to.
#[derive(Default)]
pub struct Renderer {
    engine: Option<Box<Engine<Patched>>>,
    format: Option<Format>,
    pub moment: Moment,
    notes: Vec<Note>,
}

impl Renderer {
    /// Takes over what the plugin has set up since.
    pub fn follow(&mut self, seat: &Seat) {
        while let Some(wiring) = seat.0.wiring.pop() {
            match wiring {
                Wiring::Join(engine) => self.engine = Some(engine),
                Wiring::Format(format) => self.format = Some(format),
            }
            if let (Some(engine), Some(format)) = (&mut self.engine, self.format) {
                engine.prepare(format);
            }
        }
    }

    /// Notes a key for the next block.
    pub fn midi(&mut self, [status, key, velocity]: [u8; 3]) {
        let (channel, key) = (status & 0x0F, key & 0x7F);
        match (status & 0xF0, velocity) {
            (0x90, 1..) => self.notes.push(Note::On {
                frame: 0,
                key,
                channel,
                velocity: f32::from(velocity) / 127.0,
            }),
            (0x80 | 0x90, _) => self.notes.push(Note::Off {
                frame: 0,
                key,
                channel,
            }),
            // All notes off
            (0xB0, _) if key == 123 => {
                let keys = 0..128;
                self.notes.extend(keys.map(|key| Note::Off {
                    frame: 0,
                    key,
                    channel,
                }));
            }
            _ => {}
        }
    }

    /// Renders the block that starts at native frame `frame`.
    pub fn render(&mut self, synth: &mut Patched, frame: u64, [left, right]: [&mut [f32]; 2]) {
        if let (Some(engine), Some(format)) = (&mut self.engine, self.format) {
            let clock = self.moment.clock(frame, format.host_rate);
            engine.set_offline(self.moment.offline);
            engine.render(synth, clock, &self.notes, self.moment.macros, [left, right]);
        } else {
            synth.play([left, right], false);
        }
        self.notes.clear();
    }
}

/// The synth's place in the studio. It has none until the host prepares the plugin, so that a host
/// that only looks for plugins starts nothing.
#[derive(Clone, Default)]
pub struct Seat(Arc<Inner>);

struct Inner {
    /// For the worker.
    wiring: ArrayQueue<Wiring>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The page, with the panel behind it.
    joined: Option<(Panel, Xmod)>,
    /// What the project says, until the synth takes its place.
    loaded: Option<String>,
}

impl Default for Inner {
    fn default() -> Self {
        Self {
            wiring: ArrayQueue::new(32),
            state: Mutex::default(),
        }
    }
}

impl Seat {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the synth's place in the studio, or goes back to the one that a project remembers. Both may
    /// come after the host has started the plugin, or never.
    ///
    /// Returns how long the plugin has to delay its input, so that its routes arrive on time.
    pub fn prepare(&self, studio: impl FnOnce() -> Studio, format: Format) -> Wait {
        let mut state = self.state();
        let loaded = state.loaded.take();
        let stays = state
            .joined
            .as_ref()
            .is_some_and(|(panel, _)| loaded.as_ref().is_none_or(|saved| panel.restore(saved)));
        if !stays {
            // The old one leaves first: its id may be the one that the project remembers.
            state.joined = None;
            let (engine, panel) = studio().join::<Patched>(&INFO, loaded.as_deref());
            if let Some(problem) = panel.problem() {
                nih_log!("XMOD: {problem}");
            }
            state.joined = Some((panel.clone(), Xmod::new(panel)));
            self.0.wiring.force_push(Wiring::Join(Box::new(engine)));
        }
        self.0.wiring.force_push(Wiring::Format(format));
        let panel = state.joined.as_ref().map(|(panel, _)| panel);
        panel.map(|panel| panel.wait(&format)).unwrap_or_default()
    }

    /// The panel, once the synth has its place.
    #[must_use]
    pub fn panel(&self) -> Option<Panel> {
        self.state().joined.as_ref().map(|(panel, _)| panel.clone())
    }

    /// Draws the page. Returns whether there is one.
    pub fn show(&self, ui: &mut Ui, rect: Rect) -> bool {
        let mut state = self.state();
        let Some((_, page)) = &mut state.joined else {
            return false;
        };
        page.show(ui, rect);
        true
    }

    /// The page's readouts, for the header.
    pub fn readouts(&self, ui: &mut Ui) {
        if let Some((_, page)) = &self.state().joined {
            page.readouts(ui);
        }
    }

    /// The page's buttons, for the header.
    pub fn tools(&self, ui: &mut Ui) {
        if let Some((_, page)) = &self.state().joined {
            page.tools(ui);
        }
    }
}

/// The host saves the synth's id, name and routes with the project.
impl PersistentField<'_, String> for Seat {
    fn set(&self, saved: String) {
        self.state().loaded = Some(saved);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&String) -> R,
    {
        let state = self.state();
        // A state that the synth has not taken over yet is newer than what the synth has.
        let joined = || state.joined.as_ref().map(|(panel, _)| panel.save());
        f(&state.loaded.clone().or_else(joined).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests;
