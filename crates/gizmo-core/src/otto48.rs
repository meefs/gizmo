//! Ensoniq OTTO48: 48-voice sample playback chip.
//!
//! The OTTO48 is undocumented. Its register map was recovered from the Fizmo
//! operating system's driver, which shows an ES5506 (OTTO) with more voices,
//! four extra address fraction bits, finer envelope ramps and a resonant filter
//! mode. Everything the ES5506 specification covers follows that specification.
//! See `docs/ARCHITECTURE.md` for the evidence behind each inferred item; the
//! resonant topology is the one behaviour that rests on inference.

use crate::patchbay::Transwave;

pub const VOICES: usize = 48;
/// Internal wave ROM size in 16-bit words (4 MB).
pub const ROM_WORDS: usize = 1 << 21;

pub mod cr {
    pub const STOP: u16 = 3;
    pub const STOP0: u16 = 1;
    pub const LEI: u16 = 4;
    pub const LPE: u16 = 8;
    pub const BLE: u16 = 0x10;
    pub const LOOP: u16 = LPE | BLE;
    pub const IRQE: u16 = 0x20;
    pub const DIR: u16 = 0x40;
    pub const IRQ: u16 = 0x80;
    pub const LP3: u16 = 0x100;
    pub const LP4: u16 = 0x200;
    pub const RES: u16 = 0x400;
    pub const BUS_SHIFT: u32 = 12;
    /// Start strobe: releases the stop bits written alongside it.
    pub const START: u32 = 1 << 19;
}

/// Fraction bits of a sample address. Whole words live in the main address
/// registers, sixteenths in the companion fraction registers.
const FRAC: u32 = 15;
const NIBBLE: u32 = FRAC - 4;
const ACC_MASK: u64 = (1 << (32 + FRAC)) - 1;

/// Address bits 28-29 select the memory: 2 is the internal wave ROM, 1 the
/// expansion socket.
const ROM_SPACE: u64 = 2;

/// Stereo output busses selected by control bits 15:12.
pub const BUSSES: usize = 16;

#[derive(Clone, Copy, Default)]
pub struct Voice {
    pub cr: u16,
    pub bus: u8,
    pub fc: u32,
    raw_ramp: [u16; 4],
    res_reg: u32,
    pub start: u64,
    pub end: u64,
    pub acc: u64,
    /// Signed address increment per sample.
    step: u64,
}

/// Fraction bits carried below the 16-bit ramped registers.
const RAMP_FRAC: u32 = 11;

/// Ramp registers hold a signed step; bit 0 selects a divide-by-eight range.
const fn ramp_step(v: u16) -> i32 {
    let step = (v & !1) as i16 as i32;
    // Increment per sample is step/256, or step/2048 with bit 0 set.
    if v & 1 != 0 { step } else { step << 3 }
}

/// 9-bit filter coefficient: `2^-s * (1 +/- 2^-m)`, sign in bit 8.
#[must_use]
pub fn res_coeff(code: u32) -> f32 {
    let s = (code & 15) as i32;
    let m = (code >> 4 & 15) as i32;
    let t = (-m as f32).exp2();
    (-s as f32).exp2() * if code & 0x100 != 0 { 1.0 - t } else { 1.0 + t }
}

/// Indices of the four ramped quantities.
const LVOL: usize = 0;
const RVOL: usize = 1;
const K1: usize = 2;
const K2: usize = 3;

/// Per-voice signal path state, one array per quantity so that neighbouring
/// voices run in the same vector operations.
#[derive(Clone)]
struct Lanes {
    /// Volumes and filter coefficients, with 11 fraction bits below the 16-bit
    /// register value so that slow ramps resolve.
    level: [[i32; VOICES]; 4],
    ramp: [[i32; VOICES]; 4],
    /// Samples for which the ramps keep running.
    count: [i32; VOICES],
    /// Filter state in register order: O4(n-1), O3(n-2), O3(n-1), O2(n-2),
    /// O2(n-1), O1(n-1).
    o: [[f32; VOICES]; 6],
    /// The two wave words around the play position, and the position between
    /// them in 1/2048ths.
    near: [i32; VOICES],
    far: [i32; VOICES],
    frac: [i32; VOICES],
    /// Volume-scaled filter outputs.
    left: [f32; VOICES],
    right: [f32; VOICES],
    /// Resonant pair coefficients.
    damp: [f32; VOICES],
    res_gain: [f32; VOICES],
    /// Decoded control bits as all-ones or all-zeros masks.
    run: [u32; VOICES],
    resonant: [u32; VOICES],
    lp3: [u32; VOICES],
    lp4: [u32; VOICES],
    moved: Moved,
}

/// What cables add to each voice in one sample period, after its registers have
/// been read. `None` leaves the value as the register has it.
#[derive(Clone, Debug)]
pub(crate) struct Moves {
    /// Whether any cable ends at the voice.
    pub moved: [bool; VOICES],
    /// Factor on the address step.
    pub step: [Option<f32>; VOICES],
    /// Another place in the wave.
    pub wave: [Option<(Transwave, f32)>; VOICES],
    /// Factors on the corner frequencies that K1 and K2 set.
    pub cutoff: [[Option<f32>; 2]; VOICES],
    pub resonance: [Option<f32>; VOICES],
    /// Factor on both volumes.
    pub level: [Option<f32>; VOICES],
    pub pan: [Option<f32>; VOICES],
}

impl Moves {
    pub(crate) const NONE: Self = Self {
        moved: [false; VOICES],
        step: [None; VOICES],
        wave: [None; VOICES],
        cutoff: [[None; 2]; VOICES],
        resonance: [None; VOICES],
        level: [None; VOICES],
        pan: [None; VOICES],
    };
}

/// What the filter and the volumes work with where cables may have moved it.
#[derive(Clone)]
struct Moved {
    k: [[f32; VOICES]; 2],
    damp: [f32; VOICES],
    res_gain: [f32; VOICES],
    gain: [[f32; VOICES]; 2],
    /// Voices that must stay within the width of the datapath.
    limit: [u32; VOICES],
}

impl Moved {
    const NONE: Self = Self {
        k: [[0.0; VOICES]; 2],
        damp: [0.0; VOICES],
        res_gain: [0.0; VOICES],
        gain: [[0.0; VOICES]; 2],
        limit: [0; VOICES],
    };
}

/// Highest value of the 12 bits of K1 and K2 that reach the multipliers.
const K_MAX: f32 = 4095.0 / 4096.0;

/// How K1 or K2 sets a corner frequency.
#[derive(Clone, Copy)]
enum Pole {
    Low,
    High,
    Resonant,
}

/// Filter coefficient `k` for a corner `by` times as high.
fn bend(k: f32, by: f32, pole: Pole) -> f32 {
    let k = match pole {
        // k = 1 - e^-w
        Pole::Low => 1.0 - (1.0 - k).powf(by),
        // 1/2 + k/2 = e^-w
        Pole::High => 2.0 * (0.5 + 0.5 * k).powf(by) - 1.0,
        // k = 2 sin(w/2), which is close to w up to the highest k
        Pole::Resonant => k * by,
    };
    k.clamp(0.0, K_MAX)
}

/// Damping and input gain of a resonant pair, `by` of the range further.
///
/// The firmware sets both from one resonance value. This follows the values
/// that it writes: damping falls to 0 along a curve, and above 70% the input
/// gain falls from 1/2 to 1/4. Cables stop short of self-oscillation, unless
/// the preset is there already.
fn resonate(damp: f32, gain: f32, by: f32) -> (f32, f32) {
    const WIDEST: f32 = 1.25;
    const CURVE: f32 = 1.25;
    const TOP: f32 = 0.92;
    let from = 1.0 - (damp / WIDEST).clamp(0.0, 1.0).powf(1.0 / CURVE);
    let to = (from + by).clamp(0.0, from.max(TOP));
    let input = |r: f32| 0.5 - 0.25 * ((r - 0.7) * 10.0).clamp(0.0, 1.0);
    (
        WIDEST * (1.0 - to).powf(CURVE),
        gain * input(to) / input(from),
    )
}

/// Turns a stereo position by `by`, where 1 is a quarter turn, from one side to
/// the other. The power stays the same.
fn turn([left, right]: [f32; 2], by: f32) -> [f32; 2] {
    use std::f32::consts::FRAC_PI_2;
    let angle = (right.atan2(left) + by * FRAC_PI_2).clamp(0.0, FRAC_PI_2);
    let (r, l) = angle.sin_cos();
    let power = left.hypot(right);
    [power * l, power * r]
}

const fn mask(on: bool) -> u32 {
    (on as u32).wrapping_neg()
}

/// Volume register (4-bit exponent, 8-bit mantissa, ES5506 format) as a gain.
///
/// The format is that of a floating-point number, so its bits only need moving
/// into place. Exponent zero shifts the mantissa out of the multiplier.
#[inline(always)]
const fn gain(level: i32) -> f32 {
    let code = level as u32 >> (RAMP_FRAC + 4);
    f32::from_bits(((code + (111 << 8)) << 15) & mask(code > 255))
}

impl Lanes {
    const fn new() -> Self {
        const F: [f32; VOICES] = [0.0; VOICES];
        const B: [u32; VOICES] = [0; VOICES];
        const I: [i32; VOICES] = [0; VOICES];
        Self {
            level: [I; 4],
            ramp: [I; 4],
            count: I,
            o: [F; 6],
            near: I,
            far: I,
            frac: I,
            left: F,
            right: F,
            damp: F,
            res_gain: F,
            run: B,
            resonant: B,
            lp3: B,
            lp4: B,
            moved: Moved::NONE,
        }
    }

    const fn control(&mut self, i: usize, cr: u16) {
        self.run[i] = mask(cr & cr::STOP == 0);
        self.resonant[i] = mask(cr & cr::RES != 0);
        self.lp3[i] = mask(cr & cr::LP3 != 0);
        self.lp4[i] = mask(cr & cr::LP4 != 0);
    }

    /// One sample period of everything that is the same for all voices, in the
    /// widest vectors the host has. Every variant computes the same bits: the
    /// operations are identical and never fused.
    #[inline(always)]
    fn run(&mut self) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the host has just been checked for AVX2.
            return unsafe { self.run_avx2() };
        }
        self.run_baseline();
    }

    #[inline(never)]
    fn run_baseline(&mut self) {
        self.envelopes();
        self.filter::<false>();
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn run_avx2(&mut self) {
        self.envelopes();
        self.filter::<false>();
    }

    /// As [`run`](Self::run), with cables.
    fn run_moved(&mut self, moves: &Moves) {
        self.envelopes();
        self.plug(moves);
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the host has just been checked for AVX2.
            return unsafe { self.filter_moved_avx2() };
        }
        self.filter_moved();
    }

    #[inline(never)]
    fn filter_moved(&mut self) {
        self.filter::<true>();
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn filter_moved_avx2(&mut self) {
        self.filter::<true>();
    }

    /// Reads the registers and adds what the cables bring. The registers stay
    /// as they are.
    fn plug(&mut self, moves: &Moves) {
        for i in 0..VOICES {
            let resonant = self.resonant[i] != 0;
            let mut k = [K1, K2].map(|n| (self.level[n][i] >> (RAMP_FRAC + 4)) as f32 / 4096.0);
            let mut pair = (self.damp[i], self.res_gain[i]);
            let mut gains = [LVOL, RVOL].map(|n| gain(self.level[n][i]));
            if moves.moved[i] && self.run[i] != 0 {
                let second = if self.lp4[i] != 0 {
                    Pole::Low
                } else {
                    Pole::High
                };
                for ((k, by), pole) in k.iter_mut().zip(moves.cutoff[i]).zip([Pole::Low, second]) {
                    if let Some(by) = by {
                        *k = bend(*k, by, if resonant { Pole::Resonant } else { pole });
                    }
                }
                if let Some(by) = moves.resonance[i]
                    && resonant
                {
                    pair = resonate(pair.0, pair.1, by);
                }
                if let Some(by) = moves.pan[i] {
                    gains = turn(gains, by);
                }
                if let Some(by) = moves.level[i] {
                    gains = gains.map(|g| g * by);
                }
            }
            let to = &mut self.moved;
            [to.k[0][i], to.k[1][i]] = k;
            (to.damp[i], to.res_gain[i]) = pair;
            [to.gain[0][i], to.gain[1][i]] = gains;
            to.limit[i] = mask(moves.moved[i]);
        }
    }

    /// Advances every voice's ramps by one sample.
    #[inline(always)]
    fn envelopes(&mut self) {
        const MAX: i32 = (0x1_0000 << RAMP_FRAC) - 1;
        for (level, ramp) in self.level.iter_mut().zip(&self.ramp) {
            for i in 0..VOICES {
                let on = -i32::from(self.count[i] > 0);
                level[i] = (level[i] + (ramp[i] & on)).clamp(0, MAX);
            }
        }
        for n in &mut self.count {
            *n -= i32::from(*n > 0);
        }
    }

    /// Runs every voice's four-pole filter and output volumes.
    ///
    /// The modes are the seven the OS names: two or three low-pass poles followed
    /// by low-pass or high-pass ones, `Resonant2LP/2LP`, `Resonant2BP/2BP` and
    /// `FilterBypass`.
    ///
    /// Both forms of every pole are computed and one is selected, which costs
    /// less than branching and keeps the loop free of control flow. Voices that
    /// are not running keep their state.
    ///
    /// `MOVED` takes the coefficients from [`Moved`], which holds the same values
    /// where no cable ends.
    #[inline(always)]
    fn filter<const MOVED: bool>(&mut self) {
        let Self {
            level,
            o,
            near,
            far,
            frac,
            left,
            right,
            damp,
            res_gain,
            run,
            resonant,
            lp3,
            lp4,
            moved,
            ..
        } = self;
        let [o0, o1, o2, o3, o4, o5] = o;
        for i in 0..VOICES {
            let k = |n: usize| (level[n][i] >> (RAMP_FRAC + 4)) as f32 * (1.0 / 4096.0);
            let (k1, k2) = if MOVED {
                (moved.k[0][i], moved.k[1][i])
            } else {
                (k(K1), k(K2))
            };
            let (damp, res_gain) = if MOVED {
                (moved.damp[i], moved.res_gain[i])
            } else {
                (damp[i], res_gain[i])
            };
            let (near, far) = (near[i] as f32, far[i] as f32);
            // The filter datapath is 18 bits wide: two bits above the sample.
            let x = 2.0 * (near + (far - near) * (frac[i] as f32 * (1.0 / 2048.0)));
            let (run, resonant, lp3, lp4) = (run[i], resonant[i], lp3[i], lp4[i]);
            let pick = |m: u32, a: f32, b: f32| f32::from_bits(a.to_bits() & m | b.to_bits() & !m);
            // Poles 1 and 2: low-pass on K1, or a resonant pair in RES mode.
            let y1 = o5[i] + k1 * (x - o5[i]);
            let plain = o4[i] + k1 * (y1 - o4[i]);
            // Band-pass and low-pass output of a resonant pair, from its state.
            let pair = |x: f32, band: f32, low: f32, k: f32| {
                let low = low + k * band;
                (band + k * (res_gain * x - low - damp * band), low)
            };
            let (band, low) = pair(x, o5[i], o4[i], k1);
            let y2 = pick(resonant, low, plain);
            // The other two RES modes: band-pass, and the filter bypassed.
            let band_pass = resonant & lp3 & lp4;
            let bypass = resonant & lp3 & !lp4;
            // Pole 3: low-pass on K1 or K2, or high-pass on K2.
            let x3 = o4[i];
            let hp = 0.5 + 0.5 * k2;
            let y3_low = o2[i] + pick(lp3, k1, k2) * (y2 - o2[i]);
            let y3 = pick(lp3 | lp4, y3_low, y2 - x3 + o2[i] * hp);
            // Pole 4: low-pass or high-pass on K2.
            let x4 = o2[i];
            let y4_low = o0[i] + k2 * (y3 - o0[i]);
            let y4 = pick(lp4, y4_low, y3 - x4 + o0[i] * hp);
            // In RES mode poles 3 and 4 are a second resonant pair, on K2. The last
            // register holds the output: low-pass, or band-pass.
            let input = pick(band_pass, band, low);
            let (last_band, last_low) =
                (pick(band_pass, o0[i], o2[i]), pick(band_pass, o2[i], o0[i]));
            let (band2, low2) = pair(input, last_band, last_low, k2);
            let y3 = pick(resonant, pick(band_pass, low2, band2), y3);
            let y4 = pick(resonant, pick(band_pass, band2, low2), y4);
            let y4 = pick(bypass, x, y4);
            let y1 = pick(resonant, band, y1);
            // The datapath cannot hold more than 18 bits. The firmware never
            // gets there, but a cable that sweeps a resonant filter can.
            let limit = |y: f32| {
                if MOVED {
                    pick(moved.limit[i], y.clamp(-131_072.0, 131_071.0), y)
                } else {
                    y
                }
            };
            let (y1, y2, y3, y4) = (limit(y1), limit(y2), limit(y3), limit(y4));
            o5[i] = pick(run, y1, o5[i]);
            o4[i] = pick(run, y2, o4[i]);
            o3[i] = pick(run, x3, o3[i]);
            o2[i] = pick(run, y3, o2[i]);
            o1[i] = pick(run, x4, o1[i]);
            o0[i] = pick(run, y4, o0[i]);
            let [l, r] = if MOVED {
                [moved.gain[0][i], moved.gain[1][i]]
            } else {
                [gain(level[LVOL][i]), gain(level[RVOL][i])]
            };
            left[i] = y4 * l;
            right[i] = y4 * r;
        }
    }
}

impl Voice {
    /// The resonance register: damping in the low nine bits, input gain above.
    #[must_use]
    pub const fn res(&self) -> u32 {
        self.res_reg
    }

    const fn set_step(&mut self) {
        let step = (self.fc as u64) << (FRAC - 11);
        self.step = if self.cr & cr::DIR == 0 {
            step
        } else {
            step.wrapping_neg()
        };
    }

    /// Size of the address step if the pitch register held `by` times as much,
    /// up to its 21 bits.
    fn raised_step(&self, by: f64) -> u64 {
        const MAX: u64 = 0x1F_FFFF << (FRAC - 11);
        ((((self.fc as u64) << (FRAC - 11)) as f64 * by) as u64).min(MAX)
    }

    /// Brings a position that a raised step took more than a whole loop past its
    /// end back to within one, so that [`wrap`](Self::wrap) can go on from there.
    fn fold(&mut self) {
        let len = self.end.saturating_sub(self.start);
        if len == 0 {
            return;
        }
        if self.cr & cr::DIR == 0 {
            self.acc = self.end + self.acc.saturating_sub(self.end) % len;
        } else {
            self.acc = self.start - self.start.saturating_sub(self.acc) % len;
        }
    }

    /// Handles the end-of-region crossing in either direction.
    #[cold]
    fn wrap(&mut self) {
        if self.cr & cr::IRQE != 0 {
            self.cr |= cr::IRQ;
        }
        let reverse = self.cr & cr::DIR != 0;
        let (from, to, over) = if reverse {
            (self.start, self.end, self.start.wrapping_sub(self.acc))
        } else {
            (self.end, self.start, self.acc.wrapping_sub(self.end))
        };
        let go = |base: u64, back: bool| if back { base.wrapping_sub(over) } else { base.wrapping_add(over) } & ACC_MASK;
        match self.cr & cr::LOOP {
            0 => self.cr |= cr::STOP0,
            cr::LPE => self.acc = go(to, reverse),
            cr::BLE => {
                // Transwave: continue at the loop start once, then ignore the
                // end until the host has supplied the next frame.
                self.acc = go(to, reverse);
                self.cr = self.cr & !cr::LOOP | cr::LEI;
            }
            _ => {
                self.acc = go(from, !reverse);
                self.cr ^= cr::DIR;
                self.set_step();
            }
        }
    }
}

#[derive(Clone)]
pub struct Otto48 {
    pub v: Box<[Voice; VOICES]>,
    lanes: Box<Lanes>,
    page: u32,
    irqv: u8,
    pub active: u32,
    mode: u32,
    /// Internal wave ROM; addresses beyond its end read as silence.
    pub rom: Box<[i16]>,
}

impl Otto48 {
    #[must_use]
    pub fn new(rom: Box<[i16]>) -> Self {
        let v = Voice {
            cr: cr::STOP,
            ..Voice::default()
        };
        Self {
            v: Box::new([v; VOICES]),
            lanes: Box::new(Lanes::new()),
            page: 0,
            irqv: 0x80,
            active: VOICES as u32,
            mode: 0,
            rom,
        }
    }

    #[must_use]
    pub const fn irq(&self) -> bool {
        self.irqv & 0x80 == 0
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x78 => {
                let v = self.irqv;
                self.irqv = 0x80;
                self.raise();
                return u32::from(v);
            }
            0x7C => return self.page,
            0x6C => return self.active - 1,
            0x70 => return self.mode,
            _ => {}
        }
        let i = (self.page & 0x3F) as usize;
        let Some(v) = self.v.get(i) else { return 0 };
        let lanes = &self.lanes;
        let reg = |n: usize| (lanes.level[n][i] >> RAMP_FRAC) as u32;
        let whole = |a: u64| (a >> FRAC) as u32;
        let lo = |a: u64| (a >> NIBBLE & 15) as u32;
        match off {
            0x00 => u32::from(v.cr),
            0x04 => v.fc,
            0x08 => reg(LVOL),
            0x0C => u32::from(v.raw_ramp[0]),
            0x10 => reg(RVOL),
            0x14 => u32::from(v.raw_ramp[1]),
            0x18 => lanes.count[i] as u32,
            0x1C => reg(K2),
            0x20 => u32::from(v.raw_ramp[2]),
            0x24 => reg(K1),
            0x28 => u32::from(v.raw_ramp[3]),
            0x2C => whole(v.start),
            0x30 => whole(v.end),
            0x34 => lo(v.end),
            0x38 => whole(v.acc),
            0x3C => lo(v.acc),
            0x48 if v.cr & cr::RES != 0 => v.res_reg,
            0x40..=0x54 => (lanes.o[(off - 0x40) as usize / 4][i] as i32 & 0x3FFFF) as u32,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, w: u32) {
        match off {
            0x7C => {
                self.page = w;
                return;
            }
            0x6C => {
                self.active = ((w & 0x3F) + 1).min(VOICES as u32);
                return;
            }
            0x70 => {
                self.mode = w;
                return;
            }
            _ => {}
        }
        let i = (self.page & 0x3F) as usize;
        let Some(v) = self.v.get_mut(i) else { return };
        let lanes = &mut *self.lanes;
        let reg = ((w & 0xFFFF) as i32) << RAMP_FRAC;
        let step = ramp_step(w as u16);
        let hi = |old: u64| u64::from(w) << FRAC | old & ((1 << FRAC) - 1);
        let lo = |old: u64| old >> FRAC << FRAC | u64::from(w & 15) << NIBBLE;
        match off {
            0x00 => {
                v.cr = w as u16;
                v.bus = (w >> cr::BUS_SHIFT & 15) as u8;
                if w & cr::START != 0 {
                    v.cr &= !cr::STOP;
                }
                v.set_step();
                lanes.control(i, v.cr);
            }
            0x04 => {
                v.fc = w & 0x1F_FFFF;
                v.set_step();
            }
            0x08 => lanes.level[LVOL][i] = reg,
            0x0C => (v.raw_ramp[0], lanes.ramp[LVOL][i]) = (w as u16, step),
            0x10 => lanes.level[RVOL][i] = reg,
            0x14 => (v.raw_ramp[1], lanes.ramp[RVOL][i]) = (w as u16, step),
            0x18 => lanes.count[i] = (w & 0x1FF) as i32,
            0x1C => lanes.level[K2][i] = reg,
            0x20 => (v.raw_ramp[2], lanes.ramp[K2][i]) = (w as u16, step),
            0x24 => lanes.level[K1][i] = reg,
            0x28 => (v.raw_ramp[3], lanes.ramp[K1][i]) = (w as u16, step),
            0x2C => v.start = hi(v.start),
            0x30 => v.end = hi(v.end),
            0x34 => v.end = lo(v.end),
            0x38 => v.acc = hi(v.acc),
            0x3C => v.acc = lo(v.acc),
            0x48 if v.cr & cr::RES != 0 => {
                v.res_reg = w;
                lanes.damp[i] = res_coeff(w & 0x1FF);
                lanes.res_gain[i] = res_coeff(w >> 9 & 0x1FF);
            }
            0x40..=0x54 => lanes.o[(off - 0x40) as usize / 4][i] = ((w << 14) as i32 >> 14) as f32,
            _ => {}
        }
    }

    /// Latches the next voice waiting for interrupt service, if any.
    fn raise(&mut self) {
        if self.irqv & 0x80 == 0 {
            return;
        }
        if let Some(i) = self.v.iter().position(|v| v.cr & cr::IRQ != 0) {
            self.v[i].cr &= !cr::IRQ;
            self.irqv = i as u8;
        }
    }

    /// Number of running voices whose volume is not zero.
    #[must_use]
    pub fn audible(&self) -> usize {
        (0..self.active as usize)
            .filter(|&i| {
                let level = |n: usize| gain(self.lanes.level[n][i]);
                self.v[i].cr & cr::STOP == 0 && level(LVOL) + level(RVOL) > 0.0
            })
            .count()
    }

    /// Filter coefficient registers K1 and K2 of voice `i`.
    #[must_use]
    pub fn filter_registers(&self, i: usize) -> (u32, u32) {
        let reg = |n: usize| (self.lanes.level[n][i] >> RAMP_FRAC) as u32;
        (reg(K1), reg(K2))
    }

    /// Sample periods that can pass before a voice may raise an interrupt; the
    /// interrupt, if any, comes in the last of them.
    #[must_use]
    pub fn quiet_periods(&self) -> u64 {
        self.quiet_periods_at(1.0)
    }

    /// As [`quiet_periods`](Self::quiet_periods), if cables raise the pitch by up
    /// to a factor of `raised`: no interrupt comes earlier than this.
    pub(crate) fn quiet_periods_at(&self, raised: f64) -> u64 {
        const WATCHED: u16 = cr::IRQE | cr::LEI | cr::STOP;
        self.v[..self.active as usize]
            .iter()
            .filter(|v| v.cr & WATCHED == cr::IRQE)
            .filter_map(|v| {
                let left = if v.cr & cr::DIR == 0 {
                    v.end.saturating_sub(v.acc)
                } else {
                    v.acc.saturating_sub(v.start)
                };
                left.checked_div(if raised > 1.0 {
                    v.raised_step(raised)
                } else {
                    u64::from(v.fc) << (FRAC - 11)
                })
            })
            .min()
            .map_or(u64::MAX, |periods| periods.saturating_add(1))
    }

    /// Renders one sample period into the stereo output busses.
    pub fn sample(&mut self, out: &mut [[f32; 2]; BUSSES]) {
        self.play::<false>(out, &Moves::NONE);
    }

    /// As [`sample`](Self::sample), with cables.
    pub(crate) fn sample_moved(&mut self, out: &mut [[f32; 2]; BUSSES], moves: &Moves) {
        self.play::<true>(out, moves);
    }

    /// What each voice played in the last sample period, both sides together.
    pub(crate) fn played(&self) -> [f32; VOICES] {
        core::array::from_fn(|i| {
            if self.v[i].cr & cr::STOP == 0 && i < self.active as usize {
                self.lanes.left[i] + self.lanes.right[i]
            } else {
                0.0
            }
        })
    }

    #[inline(always)]
    fn play<const MOVED: bool>(&mut self, out: &mut [[f32; 2]; BUSSES], moves: &Moves) {
        let mut irq = false;
        let mut ended = 0_u64;
        let rom = &*self.rom;
        let lanes = &mut *self.lanes;
        for (i, v) in self.v[..self.active as usize].iter_mut().enumerate() {
            if lanes.run[i] == 0 {
                continue;
            }
            let word = v.acc >> FRAC;
            let word = match moves.wave[i] {
                Some((wave, by)) if MOVED => word.wrapping_add_signed(wave.shift(word, by)),
                _ => word,
            };
            let addr = (word & 0xFFF_FFFF) as usize;
            let (near, far) = match rom.get(addr..addr + 2) {
                Some(&[near, far]) if word >> 28 & 3 == ROM_SPACE => (near, far),
                _ => (0, 0),
            };
            lanes.near[i] = near.into();
            lanes.far[i] = far.into();
            lanes.frac[i] = (v.acc >> 4) as i32 & 0x7FF;
            let step = match moves.step[i] {
                Some(by) if MOVED => {
                    let step = v.raised_step(by.into());
                    if v.cr & cr::DIR == 0 {
                        step
                    } else {
                        step.wrapping_neg()
                    }
                }
                _ => v.step,
            };
            v.acc = v.acc.wrapping_add(step) & ACC_MASK;
            let past = if v.cr & cr::DIR == 0 {
                v.acc > v.end
            } else {
                v.acc < v.start
            };
            if past && v.cr & cr::LEI == 0 {
                if MOVED && moves.step[i].is_some() {
                    v.fold();
                }
                v.wrap();
                irq |= v.cr & cr::IRQ != 0;
                ended |= u64::from(v.cr & cr::STOP != 0) << i;
            }
        }
        if MOVED {
            lanes.run_moved(moves);
        } else {
            lanes.run();
        }
        *out = [[0.0; 2]; BUSSES];
        for (i, v) in self.v[..self.active as usize].iter().enumerate() {
            if lanes.run[i] != 0 {
                let [left, right] = &mut out[usize::from(v.bus & 15)];
                *left += lanes.left[i];
                *right += lanes.right[i];
            }
        }
        // A voice that ran off its end still played this period.
        while ended != 0 {
            lanes.run[ended.trailing_zeros() as usize] = 0;
            ended &= ended - 1;
        }
        if irq {
            self.raise();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_follow_the_logarithmic_format() {
        for code in 0..4096 {
            let want = if code < 256 {
                0.0
            } else {
                (256 + (code & 255)) as f32 / 512.0 * ((code >> 8) as f32 - 15.0).exp2()
            };
            assert_eq!(gain(code << (RAMP_FRAC + 4)), want, "code {code:x}");
        }
    }

    /// A voice playing a ramp in internal ROM at unity pitch.
    fn playing(control: u32, end: u32) -> Otto48 {
        let mut o = Otto48::new((0..64).map(|i| i * 100).collect());
        let space = (ROM_SPACE as u32) << 28;
        for (reg, v) in [
            (0x7C, 5),
            (0x04, 0x800),
            (0x08, 0xFFFF),
            (0x10, 0xFFFF),
            (0x24, 0xFFFF),
            (0x1C, 0xFFFF),
            (0x2C, space | 4),
            (0x30, space | end),
            (0x34, 0),
            (0x38, space | 4),
            (0x3C, 0),
            (0x00, control | u32::from(cr::LP3 | cr::LP4)),
        ] {
            o.write(reg, v);
        }
        o
    }

    #[test]
    fn interrupts_arrive_exactly_when_predicted() {
        for (fc, end) in [(0x800, 20), (0x2AB, 9), (0x1FFF, 60)] {
            let mut o = playing(u32::from(cr::IRQE | cr::LPE), end);
            o.write(0x04, fc);
            let due = o.quiet_periods();
            let mut bus = [[0.0; 2]; BUSSES];
            let came = (1..1000).find(|_| {
                o.sample(&mut bus);
                o.irq()
            });
            assert_eq!(came, Some(due), "fc {fc:x}");
            assert_eq!((o.read(0x78), o.irq()), (5, false));
        }
    }

    #[test]
    fn a_raised_pitch_brings_no_interrupt_before_its_time() {
        for by in [0.5, 1.0, 1.7, 8.0, 300.0] {
            for control in [cr::LPE, cr::LPE | cr::BLE, cr::LPE | cr::DIR] {
                let mut o = playing(u32::from(cr::IRQE | control), 40);
                let mut moves = Moves::NONE;
                (moves.moved[5], moves.step[5]) = (true, Some(by));
                let due = o.quiet_periods_at(f64::from(by).max(1.0));
                let mut bus = [[0.0; 2]; BUSSES];
                let came = (1..1000).find(|_| {
                    o.sample_moved(&mut bus, &moves);
                    o.irq()
                });
                assert!(came.is_some_and(|came| came >= due), "{by}: {came:?} {due}");
                let v = &o.v[5];
                assert!((v.start..=v.end).contains(&v.acc), "within the loop");
                assert_eq!(o.read(0x04), 0x800, "the register keeps its value");
            }
        }
    }

    #[test]
    fn a_transwave_loop_waits_for_the_next_frame() {
        let mut o = playing(u32::from(cr::IRQE | cr::BLE), 10);
        let mut bus = [[0.0; 2]; BUSSES];
        (0..7).for_each(|_| o.sample(&mut bus));
        assert_eq!(
            o.v[5].cr & (cr::LOOP | cr::LEI),
            cr::LEI,
            "loop ends are ignored until rewritten"
        );
        assert_eq!(
            o.read(0x38) & 0xFFFF,
            5,
            "playback continued from the start address"
        );
    }

    #[test]
    fn ramps_stop_when_the_count_runs_out() {
        let mut o = playing(0, 60);
        o.write(0x08, 0x8000);
        o.write(0x0C, 0x0100); // one register step per sample
        o.write(0x18, 10);
        let mut bus = [[0.0; 2]; BUSSES];
        (0..20).for_each(|_| o.sample(&mut bus));
        assert_eq!((o.read(0x08), o.read(0x18)), (0x800A, 0));
    }

    /// Level of a sine of `hz` after the filter, in dB, with both cutoffs at `k`.
    fn response(mode: u16, k: f32, hz: f32) -> f32 {
        response_moved(mode, [k; 2], hz, &Moves::NONE)
    }

    fn response_moved(mode: u16, k: [f32; 2], hz: f32, moves: &Moves) -> f32 {
        const LEN: usize = 4096;
        let turns = (hz * LEN as f32 / 44_100.0).round() / LEN as f32;
        let wave = |i: usize| (i as f32 * turns * std::f32::consts::TAU).sin() * 4000.0;
        let mut o = Otto48::new((0..LEN + 16).map(|i| wave(i) as i16).collect());
        let space = (ROM_SPACE as u32) << 28;
        let [k1, k2] = k.map(|k| (k * 65536.0) as u32);
        for (reg, v) in [
            (0x7C, 5),
            (0x04, 0x800),
            (0x08, 0xFFFF),
            (0x10, 0xFFFF),
            (0x24, k1),
            (0x1C, k2),
            (0x2C, space | 4),
            (0x30, space | (LEN as u32 + 4)),
            (0x34, 0),
            (0x38, space | 4),
            (0x3C, 0),
            (0x00, u32::from(cr::LPE | mode)),
            (0x48, 0x110 << 9 | 0x24), // input gain 1/2, damping near 0.08
        ] {
            o.write(reg, v);
        }
        let mut power = 0.0;
        for i in 0..3 * LEN {
            let mut bus = [[0.0; 2]; BUSSES];
            o.sample_moved(&mut bus, moves);
            if i >= 2 * LEN {
                power += bus.iter().map(|b| b[0] * b[0]).sum::<f32>();
            }
        }
        10.0 * power.max(1e-20).log10()
    }

    #[test]
    fn resonant_modes_have_the_shapes_the_os_names() {
        // K for a corner near 1 kHz.
        let k = 1.0 - (-std::f32::consts::TAU * 1000.0 / 44_100.0).exp();
        let shape = |mode| [100.0, 1000.0, 8000.0].map(|hz| response(mode, k, hz));
        let [low, peak, high] = shape(cr::RES | cr::LP4);
        assert!(peak > low + 6.0 && low > high + 40.0, "Resonant2LP/2LP");
        let [low, peak, high] = shape(cr::RES | cr::LP3 | cr::LP4);
        assert!(peak > low + 30.0 && peak > high + 30.0, "Resonant2BP/2BP");
        let [low, mid, high] = shape(cr::RES | cr::LP3);
        assert!(
            (low - mid).abs() < 0.5 && (high - mid).abs() < 0.5,
            "FilterBypass: {low} {mid} {high}"
        );
    }

    #[test]
    fn a_cable_moves_the_corner_by_octaves() {
        let w = |hz: f32| std::f32::consts::TAU * hz / 44_100.0;
        let low = |hz: f32| 1.0 - (-w(hz)).exp();
        let high = |hz: f32| 2.0 * (-w(hz)).exp() - 1.0;
        let pair = |hz: f32| 2.0 * (w(hz) / 2.0).sin();
        type Law<'a> = &'a dyn Fn(f32) -> f32;
        let modes: [(u16, Law<'_>, [bool; 2]); 3] = [
            (cr::LP3 | cr::LP4, &low, [true, true]),
            // K1 is a low-pass here all the same, so only K2 moves.
            (0, &high, [false, true]),
            (cr::RES | cr::LP4, &pair, [true, true]),
        ];
        for (mode, law, [first, second]) in modes {
            let mut moves = Moves::NONE;
            moves.moved[5] = true;
            moves.cutoff[5] = [first.then_some(2.0), second.then_some(2.0)];
            for hz in [250.0, 1000.0, 1900.0, 2100.0, 6000.0] {
                let (from, to) = (law(1000.0), law(2000.0));
                let moved = response_moved(mode, [from; 2], hz, &moves);
                let k1 = if first { to } else { from };
                let set = response_moved(mode, [k1, to], hz, &Moves::NONE);
                assert!((moved - set).abs() < 1.0, "{mode:x} {hz}: {moved} {set}");
            }
        }
    }

    #[test]
    fn resonance_follows_the_firmware_and_stops_before_it_whistles() {
        // Damping and gain that the firmware writes for resonance 20, 36 and 48 of 50.
        for (set, damp, gain) in [(0.4, 0.53, 0.5), (0.72, 0.25, 0.44), (0.96, 0.08, 0.23)] {
            let (d, g) = resonate(1.25, 0.5, set);
            let (d, g) = (d / damp, g / gain);
            assert!(
                (0.6..1.6).contains(&d) && (0.7..1.3).contains(&g),
                "{set}: {d} {g}"
            );
        }
        assert!(resonate(0.5, 0.5, 5.0).0 > 0.04);
        assert_eq!(
            resonate(0.0, 0.002, 1.0).0,
            0.0,
            "the preset whistles already"
        );
        assert_eq!(resonate(0.5, 0.5, -5.0).0, 1.25);
    }

    #[test]
    fn a_turn_keeps_the_power() {
        let [l, r] = turn([0.3, 0.1], 0.2);
        assert!((l.hypot(r) - 0.3f32.hypot(0.1)).abs() < 1e-6 && l < 0.3 && r > 0.1);
        assert_eq!(turn([0.0, 0.0], 1.0), [0.0, 0.0]);
    }
}
