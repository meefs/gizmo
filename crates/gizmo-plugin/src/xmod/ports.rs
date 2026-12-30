//! Everything that the synth shares, and why it does not share the rest.
//!
//! Projects store the ids, so they never change. `ids.txt` lists them.

use gizmo_core::params::{
    ENVELOPES, FILTER_1, FILTER_2, KEYS, LEVEL, LFO, NOISE, PITCH, Param, WAVE,
};
use gizmo_core::patchbay::Socket;
use gizmo_core::settings::SETTINGS;
use nih_plug::prelude::Params;
use zerosize_xmod::{DestInfo, Fold, PortId, Rate, Scope, Share, SourceInfo, Unit};

use crate::engine::Shared;
use crate::files::Store;
use crate::params::GizmoParams;
use crate::patch::Target;

/// Where a source comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Signal {
    Lfo,
    Env(usize),
    Noise,
    SmoothNoise,
    Out,
}

/// A controller, by where its value is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Controller {
    /// One of the five FIZMO knobs, as the host has it.
    Knob(usize),
    Wheel,
    Pressure,
    Volume,
    Bend,
    Pedal,
    Sustain,
    Sostenuto,
    System(usize),
}

/// What a source port is connected to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tap {
    Oscillator(Signal, usize),
    Controller(Controller),
}

/// Where a destination's cable ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Oscillator(Socket, usize),
    /// The same socket of all oscillators.
    All(Socket),
    /// Both filters of all oscillators.
    AllCutoffs,
    /// An effect bus, by its place in the FX Bus setting.
    Bus(usize),
    LineIn,
    /// Not shared.
    Nowhere,
}

/// Writes the source ports from one list.
macro_rules! sources {
    (
        oscillators { $($osc:ident $osc_id:literal $group:literal $osc_name:literal $signal:expr, $slot:literal;)* }
        controllers { $($ctl:ident $ctl_id:literal $ctl_name:literal $controller:expr;)* }
    ) => {
        zerosize_xmod::ports! {
            /// What the others hear.
            pub enum Source { $($osc,)* $($ctl,)* }
        }

        pub(super) const fn tap(source: Source) -> Tap {
            match source {
                $(Source::$osc => Tap::Oscillator($signal, $slot),)*
                $(Source::$ctl => Tap::Controller($controller),)*
            }
        }

        pub(super) const fn source(source: Source) -> Share<SourceInfo> {
            Share::Shared(match source {
                $(Source::$osc => modulator($osc_id, $group, $osc_name, $signal),)*
                $(Source::$ctl => performance($ctl_id, $ctl_name, $controller),)*
            })
        }
    };
}

/// Writes the destination ports from one list, with those that are not shared.
macro_rules! dests {
    (
        shared { $($port:ident $id:literal $group:literal $name:literal $end:expr;)* }
        kept { $($kept:ident $kept_id:literal $why:ident,)* }
    ) => {
        zerosize_xmod::ports! {
            /// What the others can move. The page offers the first one first.
            pub enum Dest { $($port,)* $($kept,)* }
        }

        pub(super) const fn end(dest: Dest) -> End {
            match dest {
                $(Dest::$port => $end,)*
                $(Dest::$kept => End::Nowhere,)*
            }
        }

        pub(super) const fn dest(dest: Dest) -> Share<DestInfo> {
            match dest {
                $(Dest::$port => Share::Shared(socket($id, $group, $name, $end)),)*
                $(Dest::$kept => Share::NotShared { id: PortId($kept_id), why: $why },)*
            }
        }
    };
}

/// The firmware updates a voice every 12 to 25 ms.
const STEP_MS: f32 = 12.0;

const fn modulator(
    id: &'static str,
    group: &'static str,
    name: &'static str,
    signal: Signal,
) -> SourceInfo {
    let audio = matches!(signal, Signal::Out);
    SourceInfo {
        id: PortId(id),
        group,
        name,
        rate: if audio { Rate::Audio } else { Rate::Control },
        scope: Scope::Voice,
        fold: if audio { Fold::Sum } else { Fold::Newest },
        // Noise that jumps is meant to jump.
        glide_ms: if matches!(signal, Signal::Out | Signal::Noise) {
            0.0
        } else {
            STEP_MS
        },
        bipolar: !matches!(signal, Signal::Env(_)),
    }
}

const fn performance(id: &'static str, name: &'static str, controller: Controller) -> SourceInfo {
    SourceInfo {
        id: PortId(id),
        group: "PLAYING",
        name,
        rate: Rate::Control,
        scope: Scope::Global,
        fold: Fold::Newest,
        glide_ms: 5.0,
        bipolar: matches!(controller, Controller::Bend),
    }
}

const fn socket(id: &'static str, group: &'static str, name: &'static str, end: End) -> DestInfo {
    let (unit, max_depth) = match end {
        End::Oscillator(socket, _) | End::All(socket) => match socket {
            Socket::Pitch => (Unit::Semitones, 60.0),
            Socket::Cutoff1 | Socket::Cutoff2 => (Unit::Octaves, 10.0),
            Socket::Level => (Unit::Gain, 1.0),
            Socket::Wave | Socket::Resonance | Socket::Pan => (Unit::Normalized, 1.0),
        },
        End::AllCutoffs => (Unit::Octaves, 10.0),
        End::Bus(_) | End::LineIn | End::Nowhere => (Unit::Sample, 1.0),
    };
    DestInfo {
        id: PortId(id),
        group,
        name,
        rate: Rate::Audio,
        scope: if matches!(end, End::Bus(_) | End::LineIn) {
            Scope::Global
        } else {
            Scope::Voice
        },
        unit,
        max_depth,
    }
}

const MOVED: &str = "it is a port of each oscillator and of all together";
const CHOICE: &str = "a choice, with nothing in between";
const FIRMWARE: &str =
    "only the instrument's own software works with it, in its memory, which XMOD never changes";
const UNHEARD: &str = "none of the instrument's effects listens to this bus";
const EFFECT: &str = "a constant inside the effect's own program; the chip has no input for it";
const NOTES: &str = "it decides which notes play and when, not how they sound";
const SETUP: &str = "it says how the instrument talks to other gear";
const HOST: &str = "it works on the host's thread, behind the synth, where no routes arrive";
const MACRO: &str = "a macro moves other things, and every synth's macros are sources already";

sources! {
    oscillators {
        S1O1Lfo "s1o1.lfo" "SOUND 1 OSC 1" "LFO" Signal::Lfo, 0;
        S1O1Env1 "s1o1.env1" "SOUND 1 OSC 1" "ENV 1" Signal::Env(0), 0;
        S1O1Env2 "s1o1.env2" "SOUND 1 OSC 1" "ENV 2" Signal::Env(1), 0;
        S1O1Env3 "s1o1.env3" "SOUND 1 OSC 1" "ENV 3" Signal::Env(2), 0;
        S1O1Noise "s1o1.noise" "SOUND 1 OSC 1" "NOISE" Signal::Noise, 0;
        S1O1SmoothNoise "s1o1.smooth_noise" "SOUND 1 OSC 1" "SMOOTH NOISE" Signal::SmoothNoise, 0;
        S1O1Out "s1o1.out" "SOUND 1 OSC 1" "OUT" Signal::Out, 0;
        S1O2Lfo "s1o2.lfo" "SOUND 1 OSC 2" "LFO" Signal::Lfo, 1;
        S1O2Env1 "s1o2.env1" "SOUND 1 OSC 2" "ENV 1" Signal::Env(0), 1;
        S1O2Env2 "s1o2.env2" "SOUND 1 OSC 2" "ENV 2" Signal::Env(1), 1;
        S1O2Env3 "s1o2.env3" "SOUND 1 OSC 2" "ENV 3" Signal::Env(2), 1;
        S1O2Noise "s1o2.noise" "SOUND 1 OSC 2" "NOISE" Signal::Noise, 1;
        S1O2SmoothNoise "s1o2.smooth_noise" "SOUND 1 OSC 2" "SMOOTH NOISE" Signal::SmoothNoise, 1;
        S1O2Out "s1o2.out" "SOUND 1 OSC 2" "OUT" Signal::Out, 1;
        S2O1Lfo "s2o1.lfo" "SOUND 2 OSC 1" "LFO" Signal::Lfo, 2;
        S2O1Env1 "s2o1.env1" "SOUND 2 OSC 1" "ENV 1" Signal::Env(0), 2;
        S2O1Env2 "s2o1.env2" "SOUND 2 OSC 1" "ENV 2" Signal::Env(1), 2;
        S2O1Env3 "s2o1.env3" "SOUND 2 OSC 1" "ENV 3" Signal::Env(2), 2;
        S2O1Noise "s2o1.noise" "SOUND 2 OSC 1" "NOISE" Signal::Noise, 2;
        S2O1SmoothNoise "s2o1.smooth_noise" "SOUND 2 OSC 1" "SMOOTH NOISE" Signal::SmoothNoise, 2;
        S2O1Out "s2o1.out" "SOUND 2 OSC 1" "OUT" Signal::Out, 2;
        S2O2Lfo "s2o2.lfo" "SOUND 2 OSC 2" "LFO" Signal::Lfo, 3;
        S2O2Env1 "s2o2.env1" "SOUND 2 OSC 2" "ENV 1" Signal::Env(0), 3;
        S2O2Env2 "s2o2.env2" "SOUND 2 OSC 2" "ENV 2" Signal::Env(1), 3;
        S2O2Env3 "s2o2.env3" "SOUND 2 OSC 2" "ENV 3" Signal::Env(2), 3;
        S2O2Noise "s2o2.noise" "SOUND 2 OSC 2" "NOISE" Signal::Noise, 3;
        S2O2SmoothNoise "s2o2.smooth_noise" "SOUND 2 OSC 2" "SMOOTH NOISE" Signal::SmoothNoise, 3;
        S2O2Out "s2o2.out" "SOUND 2 OSC 2" "OUT" Signal::Out, 3;
        S3O1Lfo "s3o1.lfo" "SOUND 3 OSC 1" "LFO" Signal::Lfo, 4;
        S3O1Env1 "s3o1.env1" "SOUND 3 OSC 1" "ENV 1" Signal::Env(0), 4;
        S3O1Env2 "s3o1.env2" "SOUND 3 OSC 1" "ENV 2" Signal::Env(1), 4;
        S3O1Env3 "s3o1.env3" "SOUND 3 OSC 1" "ENV 3" Signal::Env(2), 4;
        S3O1Noise "s3o1.noise" "SOUND 3 OSC 1" "NOISE" Signal::Noise, 4;
        S3O1SmoothNoise "s3o1.smooth_noise" "SOUND 3 OSC 1" "SMOOTH NOISE" Signal::SmoothNoise, 4;
        S3O1Out "s3o1.out" "SOUND 3 OSC 1" "OUT" Signal::Out, 4;
        S3O2Lfo "s3o2.lfo" "SOUND 3 OSC 2" "LFO" Signal::Lfo, 5;
        S3O2Env1 "s3o2.env1" "SOUND 3 OSC 2" "ENV 1" Signal::Env(0), 5;
        S3O2Env2 "s3o2.env2" "SOUND 3 OSC 2" "ENV 2" Signal::Env(1), 5;
        S3O2Env3 "s3o2.env3" "SOUND 3 OSC 2" "ENV 3" Signal::Env(2), 5;
        S3O2Noise "s3o2.noise" "SOUND 3 OSC 2" "NOISE" Signal::Noise, 5;
        S3O2SmoothNoise "s3o2.smooth_noise" "SOUND 3 OSC 2" "SMOOTH NOISE" Signal::SmoothNoise, 5;
        S3O2Out "s3o2.out" "SOUND 3 OSC 2" "OUT" Signal::Out, 5;
        S4O1Lfo "s4o1.lfo" "SOUND 4 OSC 1" "LFO" Signal::Lfo, 6;
        S4O1Env1 "s4o1.env1" "SOUND 4 OSC 1" "ENV 1" Signal::Env(0), 6;
        S4O1Env2 "s4o1.env2" "SOUND 4 OSC 1" "ENV 2" Signal::Env(1), 6;
        S4O1Env3 "s4o1.env3" "SOUND 4 OSC 1" "ENV 3" Signal::Env(2), 6;
        S4O1Noise "s4o1.noise" "SOUND 4 OSC 1" "NOISE" Signal::Noise, 6;
        S4O1SmoothNoise "s4o1.smooth_noise" "SOUND 4 OSC 1" "SMOOTH NOISE" Signal::SmoothNoise, 6;
        S4O1Out "s4o1.out" "SOUND 4 OSC 1" "OUT" Signal::Out, 6;
        S4O2Lfo "s4o2.lfo" "SOUND 4 OSC 2" "LFO" Signal::Lfo, 7;
        S4O2Env1 "s4o2.env1" "SOUND 4 OSC 2" "ENV 1" Signal::Env(0), 7;
        S4O2Env2 "s4o2.env2" "SOUND 4 OSC 2" "ENV 2" Signal::Env(1), 7;
        S4O2Env3 "s4o2.env3" "SOUND 4 OSC 2" "ENV 3" Signal::Env(2), 7;
        S4O2Noise "s4o2.noise" "SOUND 4 OSC 2" "NOISE" Signal::Noise, 7;
        S4O2SmoothNoise "s4o2.smooth_noise" "SOUND 4 OSC 2" "SMOOTH NOISE" Signal::SmoothNoise, 7;
        S4O2Out "s4o2.out" "SOUND 4 OSC 2" "OUT" Signal::Out, 7;
    }
    controllers {
        KnobF "f" "F KNOB" Controller::Knob(0);
        KnobI "i" "I KNOB" Controller::Knob(1);
        KnobZ "z" "Z KNOB" Controller::Knob(2);
        KnobM "m" "M KNOB" Controller::Knob(3);
        KnobO "o" "O KNOB" Controller::Knob(4);
        Wheel "wheel" "MOD WHEEL" Controller::Wheel;
        Pressure "pressure" "PRESSURE" Controller::Pressure;
        Volume "volume" "VOLUME" Controller::Volume;
        Bend "bend" "PITCH WHEEL" Controller::Bend;
        Pedal "pedal" "FOOT PEDAL" Controller::Pedal;
        Sustain "sustain" "SUSTAIN" Controller::Sustain;
        Sostenuto "sostenuto" "SOSTENUTO" Controller::Sostenuto;
        System1 "sys1" "SYS 1" Controller::System(0);
        System2 "sys2" "SYS 2" Controller::System(1);
        System3 "sys3" "SYS 3" Controller::System(2);
        System4 "sys4" "SYS 4" Controller::System(3);
    }
}

dests! {
    shared {
        AllCutoff "all.cutoff" "ALL" "CUTOFF" End::AllCutoffs;
        AllResonance "all.resonance" "ALL" "RESONANCE" End::All(Socket::Resonance);
        AllPitch "all.pitch" "ALL" "PITCH" End::All(Socket::Pitch);
        AllWave "all.wave" "ALL" "WAVE POSITION" End::All(Socket::Wave);
        AllLevel "all.level" "ALL" "LEVEL" End::All(Socket::Level);
        AllPan "all.pan" "ALL" "PAN" End::All(Socket::Pan);
        S1O1Cutoff1 "s1o1.cutoff1" "SOUND 1 OSC 1" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 0);
        S1O1Cutoff2 "s1o1.cutoff2" "SOUND 1 OSC 1" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 0);
        S1O1Resonance "s1o1.resonance" "SOUND 1 OSC 1" "RESONANCE" End::Oscillator(Socket::Resonance, 0);
        S1O1Pitch "s1o1.pitch" "SOUND 1 OSC 1" "PITCH" End::Oscillator(Socket::Pitch, 0);
        S1O1Wave "s1o1.wave" "SOUND 1 OSC 1" "WAVE POSITION" End::Oscillator(Socket::Wave, 0);
        S1O1Level "s1o1.level" "SOUND 1 OSC 1" "LEVEL" End::Oscillator(Socket::Level, 0);
        S1O1Pan "s1o1.pan" "SOUND 1 OSC 1" "PAN" End::Oscillator(Socket::Pan, 0);
        S1O2Cutoff1 "s1o2.cutoff1" "SOUND 1 OSC 2" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 1);
        S1O2Cutoff2 "s1o2.cutoff2" "SOUND 1 OSC 2" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 1);
        S1O2Resonance "s1o2.resonance" "SOUND 1 OSC 2" "RESONANCE" End::Oscillator(Socket::Resonance, 1);
        S1O2Pitch "s1o2.pitch" "SOUND 1 OSC 2" "PITCH" End::Oscillator(Socket::Pitch, 1);
        S1O2Wave "s1o2.wave" "SOUND 1 OSC 2" "WAVE POSITION" End::Oscillator(Socket::Wave, 1);
        S1O2Level "s1o2.level" "SOUND 1 OSC 2" "LEVEL" End::Oscillator(Socket::Level, 1);
        S1O2Pan "s1o2.pan" "SOUND 1 OSC 2" "PAN" End::Oscillator(Socket::Pan, 1);
        S2O1Cutoff1 "s2o1.cutoff1" "SOUND 2 OSC 1" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 2);
        S2O1Cutoff2 "s2o1.cutoff2" "SOUND 2 OSC 1" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 2);
        S2O1Resonance "s2o1.resonance" "SOUND 2 OSC 1" "RESONANCE" End::Oscillator(Socket::Resonance, 2);
        S2O1Pitch "s2o1.pitch" "SOUND 2 OSC 1" "PITCH" End::Oscillator(Socket::Pitch, 2);
        S2O1Wave "s2o1.wave" "SOUND 2 OSC 1" "WAVE POSITION" End::Oscillator(Socket::Wave, 2);
        S2O1Level "s2o1.level" "SOUND 2 OSC 1" "LEVEL" End::Oscillator(Socket::Level, 2);
        S2O1Pan "s2o1.pan" "SOUND 2 OSC 1" "PAN" End::Oscillator(Socket::Pan, 2);
        S2O2Cutoff1 "s2o2.cutoff1" "SOUND 2 OSC 2" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 3);
        S2O2Cutoff2 "s2o2.cutoff2" "SOUND 2 OSC 2" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 3);
        S2O2Resonance "s2o2.resonance" "SOUND 2 OSC 2" "RESONANCE" End::Oscillator(Socket::Resonance, 3);
        S2O2Pitch "s2o2.pitch" "SOUND 2 OSC 2" "PITCH" End::Oscillator(Socket::Pitch, 3);
        S2O2Wave "s2o2.wave" "SOUND 2 OSC 2" "WAVE POSITION" End::Oscillator(Socket::Wave, 3);
        S2O2Level "s2o2.level" "SOUND 2 OSC 2" "LEVEL" End::Oscillator(Socket::Level, 3);
        S2O2Pan "s2o2.pan" "SOUND 2 OSC 2" "PAN" End::Oscillator(Socket::Pan, 3);
        S3O1Cutoff1 "s3o1.cutoff1" "SOUND 3 OSC 1" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 4);
        S3O1Cutoff2 "s3o1.cutoff2" "SOUND 3 OSC 1" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 4);
        S3O1Resonance "s3o1.resonance" "SOUND 3 OSC 1" "RESONANCE" End::Oscillator(Socket::Resonance, 4);
        S3O1Pitch "s3o1.pitch" "SOUND 3 OSC 1" "PITCH" End::Oscillator(Socket::Pitch, 4);
        S3O1Wave "s3o1.wave" "SOUND 3 OSC 1" "WAVE POSITION" End::Oscillator(Socket::Wave, 4);
        S3O1Level "s3o1.level" "SOUND 3 OSC 1" "LEVEL" End::Oscillator(Socket::Level, 4);
        S3O1Pan "s3o1.pan" "SOUND 3 OSC 1" "PAN" End::Oscillator(Socket::Pan, 4);
        S3O2Cutoff1 "s3o2.cutoff1" "SOUND 3 OSC 2" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 5);
        S3O2Cutoff2 "s3o2.cutoff2" "SOUND 3 OSC 2" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 5);
        S3O2Resonance "s3o2.resonance" "SOUND 3 OSC 2" "RESONANCE" End::Oscillator(Socket::Resonance, 5);
        S3O2Pitch "s3o2.pitch" "SOUND 3 OSC 2" "PITCH" End::Oscillator(Socket::Pitch, 5);
        S3O2Wave "s3o2.wave" "SOUND 3 OSC 2" "WAVE POSITION" End::Oscillator(Socket::Wave, 5);
        S3O2Level "s3o2.level" "SOUND 3 OSC 2" "LEVEL" End::Oscillator(Socket::Level, 5);
        S3O2Pan "s3o2.pan" "SOUND 3 OSC 2" "PAN" End::Oscillator(Socket::Pan, 5);
        S4O1Cutoff1 "s4o1.cutoff1" "SOUND 4 OSC 1" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 6);
        S4O1Cutoff2 "s4o1.cutoff2" "SOUND 4 OSC 1" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 6);
        S4O1Resonance "s4o1.resonance" "SOUND 4 OSC 1" "RESONANCE" End::Oscillator(Socket::Resonance, 6);
        S4O1Pitch "s4o1.pitch" "SOUND 4 OSC 1" "PITCH" End::Oscillator(Socket::Pitch, 6);
        S4O1Wave "s4o1.wave" "SOUND 4 OSC 1" "WAVE POSITION" End::Oscillator(Socket::Wave, 6);
        S4O1Level "s4o1.level" "SOUND 4 OSC 1" "LEVEL" End::Oscillator(Socket::Level, 6);
        S4O1Pan "s4o1.pan" "SOUND 4 OSC 1" "PAN" End::Oscillator(Socket::Pan, 6);
        S4O2Cutoff1 "s4o2.cutoff1" "SOUND 4 OSC 2" "FILTER 1 CUTOFF" End::Oscillator(Socket::Cutoff1, 7);
        S4O2Cutoff2 "s4o2.cutoff2" "SOUND 4 OSC 2" "FILTER 2 CUTOFF" End::Oscillator(Socket::Cutoff2, 7);
        S4O2Resonance "s4o2.resonance" "SOUND 4 OSC 2" "RESONANCE" End::Oscillator(Socket::Resonance, 7);
        S4O2Pitch "s4o2.pitch" "SOUND 4 OSC 2" "PITCH" End::Oscillator(Socket::Pitch, 7);
        S4O2Wave "s4o2.wave" "SOUND 4 OSC 2" "WAVE POSITION" End::Oscillator(Socket::Wave, 7);
        S4O2Level "s4o2.level" "SOUND 4 OSC 2" "LEVEL" End::Oscillator(Socket::Level, 7);
        S4O2Pan "s4o2.pan" "SOUND 4 OSC 2" "PAN" End::Oscillator(Socket::Pan, 7);
        FxInsert "fx.insert" "FX INPUTS" "INSERT" End::Bus(0);
        FxLightReverb "fx.light_reverb" "FX INPUTS" "LIGHT REVERB" End::Bus(2);
        FxMediumReverb "fx.medium_reverb" "FX INPUTS" "MEDIUM REVERB" End::Bus(3);
        FxWetReverb "fx.wet_reverb" "FX INPUTS" "WET REVERB" End::Bus(4);
        FxDry "fx.dry" "FX INPUTS" "DRY" End::Bus(5);
        LineIn "line_in" "FX INPUTS" "LINE IN" End::LineIn;
    }
    kept {
        FxChorus "fx.chorus" UNHEARD,
        Gain "gain" HOST,
        Macro1 "macro1" MACRO,
        Macro2 "macro2" MACRO,
        Macro3 "macro3" MACRO,
        Macro4 "macro4" MACRO,
        SoundEnable "sound.enable" CHOICE,
        WaveNumber "wave.number" CHOICE,
        LevelOscillator "level.oscillator" CHOICE,
        LevelVolume "level.volume" MOVED,
        LevelPan "level.pan" MOVED,
        LevelFxBus "level.fx_bus" CHOICE,
        LevelVolModSource "level.vol_mod_source" CHOICE,
        LevelVolModAmount "level.vol_mod_amount" FIRMWARE,
        LevelPanModSource "level.pan_mod_source" CHOICE,
        LevelPanModAmount "level.pan_mod_amount" FIRMWARE,
        LevelRolloffMode "level.rolloff_mode" CHOICE,
        LevelRolloffKey "level.rolloff_key" FIRMWARE,
        LevelRolloffSlope "level.rolloff_slope" FIRMWARE,
        KeysKeyLow "keys.key_low" NOTES,
        KeysKeyHigh "keys.key_high" NOTES,
        KeysVelocityLow "keys.velocity_low" NOTES,
        KeysVelocityHigh "keys.velocity_high" NOTES,
        KeysDelayLow "keys.delay_low" NOTES,
        KeysDelayHigh "keys.delay_high" NOTES,
        KeysTrigger "keys.trigger" NOTES,
        KeysTriggerLow "keys.trigger_low" NOTES,
        KeysTriggerHigh "keys.trigger_high" NOTES,
        KeysVoiceMode "keys.voice_mode" CHOICE,
        KeysKeyGroup "keys.key_group" NOTES,
        KeysPitchBend "keys.pitch_bend" CHOICE,
        KeysSustainPedal "keys.sustain_pedal" CHOICE,
        PitchSemitone "pitch.semitone" MOVED,
        PitchFine "pitch.fine" MOVED,
        PitchKeyTrack "pitch.key_track" FIRMWARE,
        PitchGlideMode "pitch.glide_mode" CHOICE,
        PitchGlideTime "pitch.glide_time" FIRMWARE,
        PitchEnv1Amount "pitch.env_1_amount" FIRMWARE,
        PitchLfoAmount "pitch.lfo_amount" FIRMWARE,
        PitchModSource "pitch.mod_source" CHOICE,
        PitchModAmount "pitch.mod_amount" FIRMWARE,
        PitchModRange "pitch.mod_range" FIRMWARE,
        WaveStart "wave.start" MOVED,
        WaveModSource "wave.mod_source" CHOICE,
        WaveModAmount "wave.mod_amount" FIRMWARE,
        WaveShift "wave.shift" MOVED,
        WaveShiftMode "wave.shift_mode" CHOICE,
        WavePlayMode "wave.play_mode" CHOICE,
        Filter1Mode "filter1.mode" CHOICE,
        Filter1Cutoff "filter1.cutoff" MOVED,
        Filter1Resonance "filter1.resonance" MOVED,
        Filter1Env2Amount "filter1.env_2_amount" FIRMWARE,
        Filter1ModSource "filter1.mod_source" CHOICE,
        Filter1ModAmount "filter1.mod_amount" FIRMWARE,
        Filter1KeyTrack "filter1.key_track" FIRMWARE,
        Filter1TrackBreak "filter1.track_break" FIRMWARE,
        Filter1Link "filter1.link" CHOICE,
        Filter2Cutoff "filter2.cutoff" MOVED,
        Filter2Resonance "filter2.resonance" MOVED,
        Filter2Env2Amount "filter2.env_2_amount" FIRMWARE,
        Filter2ModSource "filter2.mod_source" CHOICE,
        Filter2ModAmount "filter2.mod_amount" FIRMWARE,
        Filter2KeyTrack "filter2.key_track" FIRMWARE,
        Filter2TrackBreak "filter2.track_break" FIRMWARE,
        LfoShape "lfo.shape" CHOICE,
        LfoRate "lfo.rate" FIRMWARE,
        LfoSync "lfo.sync" CHOICE,
        LfoDepth "lfo.depth" FIRMWARE,
        LfoDelay "lfo.delay" FIRMWARE,
        LfoStartPhase "lfo.start_phase" FIRMWARE,
        LfoKeyRestart "lfo.key_restart" CHOICE,
        LfoDepthSource "lfo.depth_source" CHOICE,
        LfoDepthAmount "lfo.depth_amount" FIRMWARE,
        LfoRateSource "lfo.rate_source" CHOICE,
        LfoRateAmount "lfo.rate_amount" FIRMWARE,
        NoiseNoiseRate "noise.noise_rate" FIRMWARE,
        NoiseNoiseSync "noise.noise_sync" CHOICE,
        Env1VelRelease "env1.vel_release" FIRMWARE,
        Env1Attack "env1.attack" FIRMWARE,
        Env1AttackLevel "env1.attack_level" FIRMWARE,
        Env1Time2 "env1.time_2" FIRMWARE,
        Env1Level2 "env1.level_2" FIRMWARE,
        Env1Time3 "env1.time_3" FIRMWARE,
        Env1Level3 "env1.level_3" FIRMWARE,
        Env1Decay "env1.decay" FIRMWARE,
        Env1Sustain "env1.sustain" FIRMWARE,
        Env1Release "env1.release" FIRMWARE,
        Env1VelLevels "env1.vel_levels" FIRMWARE,
        Env1VelAttack "env1.vel_attack" FIRMWARE,
        Env1KeyScaling "env1.key_scaling" FIRMWARE,
        Env1Mode "env1.mode" CHOICE,
        Env1VelCurve "env1.vel_curve" FIRMWARE,
        Env2VelRelease "env2.vel_release" FIRMWARE,
        Env2Attack "env2.attack" FIRMWARE,
        Env2AttackLevel "env2.attack_level" FIRMWARE,
        Env2Time2 "env2.time_2" FIRMWARE,
        Env2Level2 "env2.level_2" FIRMWARE,
        Env2Time3 "env2.time_3" FIRMWARE,
        Env2Level3 "env2.level_3" FIRMWARE,
        Env2Decay "env2.decay" FIRMWARE,
        Env2Sustain "env2.sustain" FIRMWARE,
        Env2Release "env2.release" FIRMWARE,
        Env2VelLevels "env2.vel_levels" FIRMWARE,
        Env2VelAttack "env2.vel_attack" FIRMWARE,
        Env2KeyScaling "env2.key_scaling" FIRMWARE,
        Env2Mode "env2.mode" CHOICE,
        Env2VelCurve "env2.vel_curve" FIRMWARE,
        Env3VelRelease "env3.vel_release" FIRMWARE,
        Env3Attack "env3.attack" FIRMWARE,
        Env3AttackLevel "env3.attack_level" FIRMWARE,
        Env3Time2 "env3.time_2" FIRMWARE,
        Env3Level2 "env3.level_2" FIRMWARE,
        Env3Time3 "env3.time_3" FIRMWARE,
        Env3Level3 "env3.level_3" FIRMWARE,
        Env3Decay "env3.decay" FIRMWARE,
        Env3Sustain "env3.sustain" FIRMWARE,
        Env3Release "env3.release" FIRMWARE,
        Env3VelLevels "env3.vel_levels" FIRMWARE,
        Env3VelAttack "env3.vel_attack" FIRMWARE,
        Env3KeyScaling "env3.key_scaling" FIRMWARE,
        Env3Mode "env3.mode" CHOICE,
        Env3VelCurve "env3.vel_curve" FIRMWARE,
        PanelInsertEffect "panel.insert_effect" CHOICE,
        PanelVariation "panel.variation" CHOICE,
        PanelReverb "panel.reverb" CHOICE,
        PanelEffectMix "panel.effect_mix" EFFECT,
        PanelReverbMix "panel.reverb_mix" EFFECT,
        PanelTempo "panel.tempo" NOTES,
        PanelArpeggiator "panel.arpeggiator" NOTES,
        PanelKeyboard "panel.keyboard" NOTES,
        PanelRange "panel.range" NOTES,
        PanelPattern "panel.pattern" NOTES,
        PanelResolution "panel.resolution" NOTES,
        PanelDuration "panel.duration" NOTES,
        PanelFeel "panel.feel" NOTES,
        PanelMinor3rds "panel.minor_3rds" NOTES,
        PanelMajor3rds "panel.major_3rds" NOTES,
        Panel4ths "panel.4ths" NOTES,
        Panel5ths "panel.5ths" NOTES,
        PanelOctaves "panel.octaves" NOTES,
        PanelLowNote "panel.low_note" NOTES,
        PanelHighNote "panel.high_note" NOTES,
        PanelTouch "panel.touch" NOTES,
        PanelCenterRange "panel.center_range" NOTES,
        PanelNoteLimit "panel.note_limit" NOTES,
        PanelHeldNotes "panel.held_notes" NOTES,
        PanelBaseChannel "panel.base_channel" SETUP,
        PanelSysexId "panel.sysex_id" SETUP,
        PanelTouchCurve "panel.touch_curve" SETUP,
        PanelFootSwitch1 "panel.foot_switch_1" SETUP,
        PanelFootSwitch2 "panel.foot_switch_2" SETUP,
        PanelPitchBend "panel.pitch_bend" SETUP,
        PanelHeldBend "panel.held_bend" SETUP,
        PanelTuning "panel.tuning" MOVED,
        PanelKeyboardOut "panel.keyboard_out" SETUP,
        PanelSys1 "panel.sys1" SETUP,
        PanelSys2 "panel.sys2" SETUP,
        PanelSys3 "panel.sys3" SETUP,
        PanelSys4 "panel.sys4" SETUP,
        PanelSendNrpn "panel.send_nrpn" SETUP,
        PanelArpMidiOut "panel.arp_midi_out" SETUP,
        PanelArpBypass "panel.arp_bypass" SETUP,
        PanelTempoSource "panel.tempo_source" SETUP,
        PanelDumpDelay "panel.dump_delay" SETUP,
        PanelLineInput "panel.line_input" CHOICE,
    }
}

/// A name of the instrument as an id: `Vel > Levels` is `vel_levels`.
fn slug(name: &str) -> String {
    let words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
    words.join("_").to_lowercase()
}

/// Every parameter that exists: those of the host, and what can be edited in
/// the instrument.
pub(super) fn inventory() -> Vec<String> {
    let groups: [(&str, &[Param]); 11] = [
        ("level", LEVEL),
        ("keys", KEYS),
        ("pitch", PITCH),
        ("wave", WAVE),
        ("filter1", FILTER_1),
        ("filter2", FILTER_2),
        ("lfo", LFO),
        ("noise", NOISE),
        ("env1", ENVELOPES[0]),
        ("env2", ENVELOPES[1]),
        ("env3", ENVELOPES[2]),
    ];
    let known = |id: u8| {
        let mut all = groups
            .iter()
            .flat_map(|(g, l)| l.iter().map(move |p| (g, p)));
        let found = all.find(|(_, p)| p.id == id);
        // A parameter outside the groups is reported by its number.
        found.map_or_else(
            || format!("osc.{id}"),
            |(g, p)| format!("{g}.{}", slug(p.name)),
        )
    };
    let name = |target: Target| match target {
        Target::Setting(n) => format!("panel.{}", slug(SETTINGS[usize::from(n)].name)),
        Target::Enable(_) => "sound.enable".to_owned(),
        Target::Wave { .. } => "wave.number".to_owned(),
        Target::Osc { id, .. } => known(id),
    };
    let params = GizmoParams::new(Shared::new(Store::default()));
    let mut ids: Vec<String> = params.param_map().into_iter().map(|(id, ..)| id).collect();
    ids.extend((0..SETTINGS.len()).map(|n| name(Target::Setting(n as u8))));
    let (sound, osc) = (0, 0);
    ids.extend([Target::Enable(sound), Target::Wave { sound, osc }].map(name));
    ids.extend(gizmo_core::params::all().map(|p| {
        name(Target::Osc {
            sound,
            osc,
            id: p.id,
        })
    }));
    ids
}
