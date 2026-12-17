//! Rack d'effets et les 12 effets de Forge. Les buffers sont alloués à la construction
//! (côté interface) ; `process` n'alloue jamais.

use super::filter::{fast_tanh, prewarp, Filter, Svf};
use super::halfband::{os4_filters, Os4, Os8};
use super::patch::FxSlot;
use crate::params::{bode_hz, FxType, SYNC_DIVS};
use std::f32::consts::PI;

pub struct FxCtx {
    pub sr: f32,
    pub bpm: f32,
    /// Distortion : ×8 (profil Maximale/Export), sinon ×4 (Économe)
    pub dist_x8: bool,
}

pub trait FxDsp: Send {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx);
    fn reset(&mut self);
    /// Clé externe (sidechain) pour le prochain `process` ; `None` = le signal lui-même.
    fn set_key(&mut self, _key: Option<(&[f32], &[f32])>) {}
}

pub struct FxInst {
    pub id: u32,
    pub kind: FxType,
    pub on: bool,
    pub eff: Vec<f32>,
    dsp: Box<dyn FxDsp>,
}

pub struct FxRack {
    pub slots: Vec<FxInst>,
}

impl FxRack {
    pub fn new(slots: &[FxSlot], sr: f32) -> FxRack {
        FxRack {
            slots: slots
                .iter()
                .map(|s| FxInst { id: s.id, kind: s.kind, on: s.on, eff: s.p.clone(), dsp: make(s.kind, sr) })
                .collect(),
        }
    }
    /// Recopie les valeurs de base (même structure de rack).
    pub fn update(&mut self, slots: &[FxSlot]) {
        for (inst, s) in self.slots.iter_mut().zip(slots) {
            if inst.id == s.id && inst.eff.len() == s.p.len() {
                inst.on = s.on;
                inst.eff.copy_from_slice(&s.p);
            }
        }
    }
    pub fn set_effective(&mut self, slot: usize, param: usize, v: f32) {
        if let Some(s) = self.slots.get_mut(slot) {
            if let Some(x) = s.eff.get_mut(param) {
                *x = v;
            }
        }
    }
    /// Clé sidechain de l'effet `slot` pour le prochain `process`.
    pub fn set_key(&mut self, slot: usize, key: Option<(&[f32], &[f32])>) {
        if let Some(s) = self.slots.get_mut(slot) {
            s.dsp.set_key(key);
        }
    }
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        for s in self.slots.iter_mut() {
            if s.on {
                s.dsp.process(&s.eff, l, r, ctx);
            }
        }
    }
    pub fn reset(&mut self) {
        for s in self.slots.iter_mut() {
            s.dsp.reset();
        }
    }
}

/// Tranche de traitement pendant qu'un réglage glisse (échantillons).
const LISSE_BLOC: usize = 16;
/// Constante de temps du glissement des réglages d'effet (s).
const LISSE_S: f32 = 0.004;
/// Nombre maximal de réglages lissés par effet.
const LISSE_MAX: usize = 32;

/// Enveloppe commune à tous les effets : quand un réglage continu change (potentiomètre,
/// automation, modulation), il glisse vers sa cible et l'effet est traité par tranches de
/// 16 échantillons. Réglages immobiles : un seul appel, résultat identique à l'effet seul.
struct Lisse {
    inner: Box<dyn FxDsp>,
    cur: [f32; LISSE_MAX],
    disc: [bool; LISSE_MAX],
    init: bool,
}

impl FxDsp for Lisse {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let n = p.len();
        if n > LISSE_MAX {
            self.inner.process(p, l, r, ctx);
            return;
        }
        if !self.init {
            self.cur[..n].copy_from_slice(p);
            self.init = true;
        }
        if self.cur[..n] == *p {
            self.inner.process(p, l, r, ctx);
            return;
        }
        let a = 1.0 - (-(LISSE_BLOC as f32) / (LISSE_S * ctx.sr.max(1.0))).exp();
        let len = l.len().min(r.len());
        let mut k = 0;
        while k < len {
            let e = (k + LISSE_BLOC).min(len);
            for i in 0..n {
                let t = p[i];
                if self.disc[i] {
                    self.cur[i] = t;
                } else {
                    let c = &mut self.cur[i];
                    *c += (t - *c) * a;
                    if (t - *c).abs() <= 1e-6 * (1.0 + t.abs()) {
                        *c = t;
                    }
                }
            }
            self.inner.process(&self.cur[..n], &mut l[k..e], &mut r[k..e], ctx);
            k = e;
        }
    }
    fn reset(&mut self) {
        self.inner.reset();
        self.init = false;
    }
}

pub fn make(kind: FxType, sr: f32) -> Box<dyn FxDsp> {
    // effets simples de piste : réglages tels quels (les effets Forge qu'ils emploient sont lissés)
    if kind.is_track_simple() {
        return make_brut(kind, sr);
    }
    let mut disc = [false; LISSE_MAX];
    for (i, d) in kind.params().iter().take(LISSE_MAX).enumerate() {
        disc[i] = d.is_discrete();
    }
    Box::new(Lisse { inner: make_brut(kind, sr), cur: [0.0; LISSE_MAX], disc, init: false })
}

fn make_brut(kind: FxType, sr: f32) -> Box<dyn FxDsp> {
    match kind {
        FxType::Hyper => Box::new(Hyper::new(sr)),
        FxType::Distortion => Box::new(Distortion::new(sr)),
        FxType::Flanger => Box::new(Flanger::new(sr)),
        FxType::Phaser => Box::new(Phaser::new()),
        FxType::Chorus => Box::new(Chorus::new(sr)),
        FxType::Delay => Box::new(Delay::new(sr)),
        FxType::Comp => Box::new(Comp::new(sr)),
        FxType::Reverb => Box::new(Reverb::new(sr)),
        FxType::Eq => Box::new(Eq::new()),
        FxType::Filter => Box::new(FilterFx::new(sr)),
        FxType::Bode => Box::new(Bode::new()),
        FxType::Utility => Box::new(Utility::new()),
        FxType::TrackDist => Box::new(TrackDist { d: make(FxType::Distortion, sr) }),
        FxType::TrackCrush => Box::new(TrackCrush { bits: make(FxType::Distortion, sr), down: make(FxType::Distortion, sr) }),
        FxType::TrackHp => Box::new(TrackPass { f: [Filter::new(sr), Filter::new(sr)], hp: true }),
        FxType::TrackLp => Box::new(TrackPass { f: [Filter::new(sr), Filter::new(sr)], hp: false }),
        FxType::TrackEq => Box::new(TrackEq3 { a: make(FxType::Eq, sr), b: make(FxType::Eq, sr) }),
        FxType::TrackChorus => Box::new(TrackChorus { c: make(FxType::Chorus, sr) }),
        FxType::TrackComp => Box::new(TrackComp { c: make(FxType::Comp, sr) }),
        FxType::TrackScComp => Box::new(ScComp::new()),
    }
}

#[inline]
fn db(x: f32) -> f32 {
    10f32.powf(x / 20.0)
}

// ---------- briques ----------

struct DelayLine {
    buf: Vec<f32>,
    w: usize,
}
impl DelayLine {
    fn new(len: usize) -> Self {
        DelayLine { buf: vec![0.0; len.max(4)], w: 0 }
    }
    #[inline]
    fn push(&mut self, x: f32) {
        self.buf[self.w] = x;
        self.w = (self.w + 1) % self.buf.len();
    }
    /// lecture fractionnaire (cubique Hermite), `d` en échantillons ≥ 1
    #[inline]
    fn read(&self, d: f32) -> f32 {
        let n = self.buf.len();
        let d = d.clamp(1.0, (n - 3) as f32);
        let rp = self.w as f32 - d + n as f32;
        let i1 = rp as usize;
        let t = rp - i1 as f32;
        let xm1 = self.buf[(i1 + n - 1) % n];
        let x0 = self.buf[i1 % n];
        let x1 = self.buf[(i1 + 1) % n];
        let x2 = self.buf[(i1 + 2) % n];
        let c1 = 0.5 * (x1 - xm1);
        let c2 = xm1 - 2.5 * x0 + 2.0 * x1 - 0.5 * x2;
        let c3 = 0.5 * (x2 - xm1) + 1.5 * (x0 - x1);
        ((c3 * t + c2) * t + c1) * t + x0
    }
    #[inline]
    fn read_int(&self, d: usize) -> f32 {
        let n = self.buf.len();
        self.buf[(self.w + n - d.min(n - 1)) % n]
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
    }
}

#[derive(Clone, Copy, Default)]
struct OnePole {
    z: f32,
}
impl OnePole {
    #[inline]
    fn lp(&mut self, x: f32, a: f32) -> f32 {
        self.z += (x - self.z) * a;
        self.z
    }
    #[inline]
    fn hp(&mut self, x: f32, a: f32) -> f32 {
        x - self.lp(x, a)
    }
}
#[inline]
fn onepole_coef(fc: f32, sr: f32) -> f32 {
    1.0 - (-2.0 * PI * fc / sr).exp()
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32, b1: f32, b2: f32, a1: f32, a2: f32,
    z1: f32, z2: f32,
}
impl Biquad {
    fn set(&mut self, kind: u8, f: f32, q: f32, gain_db: f32, sr: f32) {
        let w = 2.0 * PI * f.clamp(10.0, sr * 0.49) / sr;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * q.max(0.05));
        let a = 10f32.powf(gain_db / 40.0);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            0 => { // low shelf
                let sa = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) - (a - 1.0) * c + sa), 2.0 * a * ((a - 1.0) - (a + 1.0) * c), a * ((a + 1.0) - (a - 1.0) * c - sa),
                 (a + 1.0) + (a - 1.0) * c + sa, -2.0 * ((a - 1.0) + (a + 1.0) * c), (a + 1.0) + (a - 1.0) * c - sa)
            }
            1 => (1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a), // peak
            2 => ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha), // HP
            3 => { // high shelf
                let sa = 2.0 * a.sqrt() * alpha;
                (a * ((a + 1.0) + (a - 1.0) * c + sa), -2.0 * a * ((a - 1.0) + (a + 1.0) * c), a * ((a + 1.0) + (a - 1.0) * c - sa),
                 (a + 1.0) - (a - 1.0) * c + sa, 2.0 * ((a - 1.0) - (a + 1.0) * c), (a + 1.0) - (a - 1.0) * c - sa)
            }
            _ => ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0, 1.0 + alpha, -2.0 * c, 1.0 - alpha), // LP
        };
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }
    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
    fn clear(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

// ---------- Hyper / Dimension ----------
struct Hyper {
    dl: [DelayLine; 2],
    dim: [DelayLine; 2],
    ph: [f32; 7],
}
impl Hyper {
    fn new(sr: f32) -> Self {
        let n = (sr * 0.06) as usize;
        Hyper { dl: [DelayLine::new(n), DelayLine::new(n)], dim: [DelayLine::new(n), DelayLine::new(n)], ph: std::array::from_fn(|i| i as f32 / 7.0) }
    }
}
impl FxDsp for Hyper {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (rate, detune, uni, mix, dsize, dmix) = (p[0], p[1], p[2] as usize, p[3], p[4], p[5]);
        let sr = ctx.sr;
        let uni = uni.clamp(1, 7);
        for k in 0..l.len() {
            let (xl, xr) = (l[k], r[k]);
            self.dl[0].push(xl);
            self.dl[1].push(xr);
            let mut wl = 0.0;
            let mut wr = 0.0;
            for u in 0..uni {
                let f = 0.1 + rate * 3.0 * (1.0 + u as f32 * 0.37);
                self.ph[u] = (self.ph[u] + f / sr).fract();
                let m = (2.0 * PI * self.ph[u]).sin();
                let d = (0.004 + 0.002 * u as f32 + m * detune * 0.003) * sr;
                let pan = if uni == 1 { 0.0 } else { -1.0 + 2.0 * u as f32 / (uni - 1) as f32 };
                let s = (self.dl[0].read(d) + self.dl[1].read(d)) * 0.5;
                wl += s * (1.0 - pan) * 0.5;
                wr += s * (1.0 + pan) * 0.5;
            }
            let g = 1.6 / (uni as f32).sqrt();
            let mut yl = xl + (wl * g - xl) * mix;
            let mut yr = xr + (wr * g - xr) * mix;
            if dmix > 0.0 {
                self.dim[0].push(yl);
                self.dim[1].push(yr);
                let d1 = (0.008 + dsize * 0.02) * sr;
                let d2 = (0.011 + dsize * 0.025) * sr;
                let cl = self.dim[1].read(d1);
                let cr = self.dim[0].read(d2);
                yl += (cl - yl * 0.0) * dmix * 0.7;
                yr += (cr - yr * 0.0) * dmix * 0.7;
            }
            l[k] = yl;
            r[k] = yr;
        }
    }
    fn reset(&mut self) {
        for d in self.dl.iter_mut().chain(self.dim.iter_mut()) {
            d.clear();
        }
    }
}

// ---------- Distortion ----------
// Courbes continues : suréchantillonnage ×4 (FIR demi-bande) + ADAA du 1er ordre, signal sec
// retardé de la même latence. Downsample : sans suréchantillonnage. Bitcrush : ancien chemin ×2
// (cubique + demi-bande court), conservé tel quel : son repli fait partie du son.
const HB: [f32; 15] = [
    -0.002_031_8, 0.0, 0.014_412_5, 0.0, -0.059_206_7, 0.0, 0.297_073_2, 0.5, 0.297_073_2, 0.0, -0.059_206_7, 0.0, 0.014_412_5, 0.0, -0.002_031_8,
];
struct Distortion {
    up: [[f32; 4]; 2],
    dn: [[f32; 15]; 2],
    svf: [Svf; 2],
    hold: [f32; 2],
    hold_ph: f32,
    /// retrait du continu (courbes asymétriques, biais)
    dc: [crate::dsp::master::DcBlock; 2],
    os: [Os8; 2],
    /// ×4 (profil Économe)
    os4: [Os4; 2],
    /// suréchantillonnage en cours (×8 ou ×4) : remise à zéro au changement
    x8: bool,
    /// entrée précédente de la courbe (ADAA), à ×4
    prev: [f64; 2],
    /// signal sec retardé de la latence du suréchantillonnage
    dry: [Vec<f32>; 2],
    dry_pos: usize,
}

/// Primitive de fast_tanh (Padé) : x²/18 + (4/3)·ln(9x² + 27), prolongée linéairement au-delà
/// de la saturation (|x| > 4,97, pente f(4,97)).
#[inline]
fn tanh_int(x: f64) -> f64 {
    const C: f64 = 4.97;
    let a = x.abs();
    let f = |x: f64| x * x / 18.0 + 4.0 / 3.0 * (9.0 * x * x + 27.0).ln();
    if a <= C {
        f(x)
    } else {
        let fc = C * (27.0 + C * C) / (27.0 + 9.0 * C * C);
        f(C) + fc * (a - C)
    }
}

impl Distortion {
    fn new(sr: f32) -> Self {
        let sr = if sr > 0.0 { sr } else { 48000.0 };
        let os = [Os8::new(sr), Os8::new(sr)];
        let f4 = os4_filters(sr);
        let os4 = [Os4::new(&f4), Os4::new(&f4)];
        let lat = os[0].latency.max(os4[0].latency);
        Distortion {
            up: [[0.0; 4]; 2],
            dn: [[0.0; 15]; 2],
            svf: [Svf::default(); 2],
            hold: [0.0; 2],
            hold_ph: 0.0,
            dc: [crate::dsp::master::DcBlock::new(sr); 2],
            os,
            os4,
            x8: true,
            prev: [0.0; 2],
            dry: [vec![0.0; lat + 1], vec![0.0; lat + 1]],
            dry_pos: 0,
        }
    }

    /// Primitive de `shape` (en f64), pour les modes à ADAA (tous sauf 8 et 12).
    #[inline]
    fn shape_int(mode: usize, xb: f64) -> f64 {
        let t0 = tanh_int(0.0);
        match mode {
            0 => tanh_int(xb),
            1 => xb.abs() - (1.0 + xb.abs()).ln(),
            2 => if xb.abs() <= 1.0 { 0.5 * xb * xb } else { xb.abs() - 0.5 },
            3 => if xb > 0.0 { xb + (-xb).exp() - 1.0 } else { -0.3 * (xb - xb.exp() + 1.0) },
            4 => if xb > 0.0 { (tanh_int(1.5 * xb) - t0) / 1.5 } else { 0.5 * (tanh_int(0.3 * xb) - t0) / 0.3 },
            5 => {
                // triangle de période 4 : f = 4|frac((x+1)/4) − ½| − 1, primitive 4·G(frac)
                let t = (xb + 1.0) * 0.25;
                let u = t - t.floor();
                let g = if u <= 0.5 { u - 2.0 * u * u } else { 2.0 * u * u - 3.0 * u + 1.0 };
                4.0 * g
            }
            6 => -(2.0 / std::f64::consts::PI) * (xb * std::f64::consts::PI * 0.5).cos(),
            7 => if xb.abs() <= 1.0 { xb.abs().powi(3) / 3.0 } else { xb.abs() - 2.0 / 3.0 },
            9 => if xb > 0.0 { tanh_int(xb) - t0 } else { (tanh_int(0.4 * xb) - t0) / 0.4 },
            10 => xb * xb.abs() - 0.5 * xb,
            11 => (2.0 / std::f64::consts::PI) * (xb * (1.5 * xb).atan() - (1.0 + 2.25 * xb * xb).ln() / 3.0),
            _ => 0.5 * xb * xb,
        }
    }

    /// Courbe avec ADAA du 1er ordre : (F(x1) − F(x0)) / (x1 − x0), ou f au milieu si x1 ≈ x0.
    #[inline]
    fn shape_adaa(mode: usize, x0: f64, x1: f64, bias: f32) -> f32 {
        let b = bias as f64 * 0.5;
        let (a, c) = (x0 + b, x1 + b);
        let d = c - a;
        let y = if d.abs() > 1e-5 {
            ((Self::shape_int(mode, c) - Self::shape_int(mode, a)) / d) as f32
        } else {
            // f(xb) au point milieu (shape ajoute le biais lui-même)
            Self::shape(mode, (0.5 * (x0 + x1)) as f32, bias, 0.0)
                + if mode == 0 { fast_tanh(bias * 0.5) } else { 0.0 }
        };
        if mode == 0 { y - fast_tanh(bias * 0.5) } else { y }
    }
    #[inline]
    fn shape(mode: usize, x: f32, bias: f32, drive: f32) -> f32 {
        let xb = x + bias * 0.5;
        let y = match mode {
            0 => fast_tanh(xb) - fast_tanh(bias * 0.5),
            1 => xb / (1.0 + xb.abs()),
            2 => xb.clamp(-1.0, 1.0),
            3 => if xb > 0.0 { 1.0 - (-xb).exp() } else { -0.3 * (1.0 - xb.exp()) },
            4 => if xb > 0.0 { fast_tanh(xb * 1.5) } else { fast_tanh(xb * 0.3) * 0.5 },
            5 => { let t = (xb + 1.0) * 0.25; let f = t - t.floor(); 4.0 * (f - 0.5).abs() - 1.0 }
            6 => (xb * PI * 0.5).sin(),
            7 => (xb * xb * xb.signum()).clamp(-1.0, 1.0),
            9 => if xb > 0.0 { fast_tanh(xb) } else { fast_tanh(xb * 0.4) },
            10 => xb.abs() * 2.0 - 0.5,
            11 => (2.0 / PI) * (xb * 1.5).atan(),
            12 => { let bits = 16.0 - drive * 14.0; let q = 2f32.powf(bits); (x * q).round() / q }
            _ => xb,
        };
        y
    }
}
impl FxDsp for Distortion {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (mode, drive, bias, fmode, ftype, ffreq, fq, mix, out) = (p[0] as usize, p[1], p[2], p[3] as usize, p[4] as usize, p[5], p[6], p[7], db(p[8]));
        let gain = if mode == 12 { 1.0 } else { db(drive * 36.0) };
        let comp = if mode == 12 { 1.0 } else { 1.0 / (1.0 + drive * 1.5) };
        let g = prewarp(ffreq, ctx.sr);
        let k = 2.0 - 1.9 * fq;
        // courbes asymétriques (exp, tube, diode, redresseur) ou biais : du continu apparaît
        let asym = bias != 0.0 || matches!(mode, 3 | 4 | 9 | 10);
        if ctx.dist_x8 != self.x8 {
            self.x8 = ctx.dist_x8;
            for o in self.os.iter_mut() {
                o.reset();
            }
            for o in self.os4.iter_mut() {
                o.reset();
            }
            self.prev = [0.0; 2];
        }
        let x8 = self.x8;
        let lat = if x8 { self.os[0].latency } else { self.os4[0].latency };
        for c in 0..2 {
            let mut k_off = 0usize;
            let buf: &mut [f32] = if c == 0 { &mut *l } else { &mut *r };
            for x in buf.iter_mut() {
                let dry = *x;
                let mut s = dry;
                let filt = |svf: &mut Svf, s: f32| { let o = svf.tick(s, g, k); match ftype { 0 => o.lp, 1 => o.bp * k, _ => o.hp } };
                if fmode == 1 {
                    s = filt(&mut self.svf[c], s);
                }
                let y = if mode != 8 && mode != 12 {
                    // ×4 + ADAA
                    let prev = &mut self.prev[c];
                    let f = |v: f32| {
                        let v = v as f64;
                        let o = Self::shape_adaa(mode, *prev, v, bias);
                        *prev = v;
                        o
                    };
                    (if x8 { self.os[c].process(s * gain, f) } else { self.os4[c].process(s * gain, f) }) * comp
                } else if mode == 8 {
                    // Downsample
                    self.hold_ph += 1.0 - drive * 0.98;
                    if c == 1 || self.hold_ph >= 1.0 {
                        if c == 0 { self.hold_ph -= self.hold_ph.floor(); }
                        self.hold[c] = s;
                    }
                    self.hold[c]
                } else {
                    // ×2 : interpolation cubique au demi-échantillon, puis FIR demi-bande
                    let h = &mut self.up[c];
                    h[0] = h[1]; h[1] = h[2]; h[2] = h[3]; h[3] = s * gain;
                    let mid = (-h[0] + 9.0 * h[1] + 9.0 * h[2] - h[3]) / 16.0;
                    let a = Self::shape(mode, mid, bias, drive);
                    let b = Self::shape(mode, h[2], bias, drive);
                    let d = &mut self.dn[c];
                    d.copy_within(2..15, 0);
                    d[13] = a;
                    d[14] = b;
                    let mut acc = 0.0;
                    for (i, &co) in HB.iter().enumerate() {
                        acc += co * d[i];
                    }
                    acc * comp
                };
                let mut y = y;
                let yd = self.dc[c].tick(y);
                if asym {
                    y = yd;
                }
                if fmode == 2 {
                    y = filt(&mut self.svf[c], y);
                }
                // sec aligné sur le traité (même latence) pour les modes suréchantillonnés ×4
                let dry = if mode != 8 && mode != 12 {
                    let line = &mut self.dry[c];
                    let n = line.len();
                    let w = (self.dry_pos + k_off) % n;
                    let d = line[(w + n - lat) % n];
                    line[w] = dry;
                    d
                } else {
                    dry
                };
                k_off += 1;
                *x = (dry + (y - dry) * mix) * out;
            }
        }
        self.dry_pos = (self.dry_pos + l.len()) % self.dry[0].len();
    }
    fn reset(&mut self) {
        self.up = [[0.0; 4]; 2];
        self.dn = [[0.0; 15]; 2];
        self.svf = [Svf::default(); 2];
        self.hold = [0.0; 2];
        self.hold_ph = 0.0;
        for d in self.dc.iter_mut() {
            d.reset();
        }
        for o in self.os.iter_mut() {
            o.reset();
        }
        for o in self.os4.iter_mut() {
            o.reset();
        }
        self.prev = [0.0; 2];
        for d in self.dry.iter_mut() {
            d.iter_mut().for_each(|x| *x = 0.0);
        }
        self.dry_pos = 0;
    }
}

// ---------- Flanger ----------
struct Flanger {
    dl: [DelayLine; 2],
    ph: f32,
    fb: [f32; 2],
}
impl Flanger {
    fn new(sr: f32) -> Self {
        Flanger { dl: [DelayLine::new((sr * 0.02) as usize), DelayLine::new((sr * 0.02) as usize)], ph: 0.0, fb: [0.0; 2] }
    }
}
impl FxDsp for Flanger {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (rate, depth, fbk, sphase, mix) = (p[0], p[1], p[2], p[3], p[4]);
        for k in 0..l.len() {
            self.ph = (self.ph + rate / ctx.sr).fract();
            for c in 0..2 {
                let ph = (self.ph + sphase * c as f32).fract();
                let tri = 1.0 - 2.0 * (2.0 * ph - 1.0).abs();
                let d = (0.0003 + (0.5 + 0.5 * tri) * depth * 0.006) * ctx.sr;
                let x = if c == 0 { l[k] } else { r[k] };
                self.dl[c].push(x + self.fb[c] * fbk);
                let w = self.dl[c].read(d);
                self.fb[c] = fast_tanh(w);
                let y = x + (w - x) * mix;
                if c == 0 { l[k] = y } else { r[k] = y }
            }
        }
    }
    fn reset(&mut self) {
        self.dl[0].clear();
        self.dl[1].clear();
        self.fb = [0.0; 2];
    }
}

// ---------- Phaser ----------
struct Phaser {
    ap: [[f32; 12]; 2],
    fb: [f32; 2],
    ph: f32,
    coef: [f32; 2],
    count: usize,
}
impl Phaser {
    fn new() -> Self {
        Phaser { ap: [[0.0; 12]; 2], fb: [0.0; 2], ph: 0.0, coef: [0.0; 2], count: 0 }
    }
}
impl FxDsp for Phaser {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (rate, depth, freq, fbk, stages, sphase, mix) = (p[0], p[1], p[2], p[3], (p[4] as usize).clamp(2, 12), p[5], p[6]);
        for k in 0..l.len() {
            self.ph = (self.ph + rate / ctx.sr).fract();
            if self.count == 0 {
                for c in 0..2 {
                    let m = (2.0 * PI * (self.ph + sphase * c as f32)).sin();
                    let f = (freq * 2f32.powf(m * depth * 2.5)).clamp(20.0, ctx.sr * 0.45);
                    let t = prewarp(f, ctx.sr);
                    self.coef[c] = (1.0 - t) / (1.0 + t);
                }
            }
            self.count = (self.count + 1) % 16;
            for c in 0..2 {
                let x = if c == 0 { l[k] } else { r[k] };
                let a = self.coef[c];
                let mut y = x + self.fb[c] * fbk;
                for s in 0..stages {
                    let out = a * y + self.ap[c][s];
                    self.ap[c][s] = y - a * out;
                    y = out;
                }
                self.fb[c] = fast_tanh(y);
                let o = x + (y - x) * mix;
                if c == 0 { l[k] = o } else { r[k] = o }
            }
        }
    }
    fn reset(&mut self) {
        *self = Phaser::new();
    }
}

// ---------- Chorus ----------
struct Chorus {
    dl: [DelayLine; 2],
    ph: f32,
    lp: [OnePole; 2],
    fb: [f32; 2],
}
impl Chorus {
    fn new(sr: f32) -> Self {
        Chorus { dl: [DelayLine::new((sr * 0.08) as usize), DelayLine::new((sr * 0.08) as usize)], ph: 0.0, lp: [OnePole::default(); 2], fb: [0.0; 2] }
    }
}
impl FxDsp for Chorus {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (rate, delay_ms, depth, fbk, lpf, mix) = (p[0], p[1], p[2], p[3], p[4], p[5]);
        let a = onepole_coef(lpf, ctx.sr);
        for k in 0..l.len() {
            self.ph = (self.ph + rate / ctx.sr).fract();
            for c in 0..2 {
                let x = if c == 0 { l[k] } else { r[k] };
                self.dl[c].push(x + self.fb[c] * fbk);
                let mut w = 0.0;
                for v in 0..2 {
                    let ph = self.ph + c as f32 * 0.25 + v as f32 * 0.5;
                    let m = (2.0 * PI * ph).sin();
                    let d = (delay_ms * (1.0 + v as f32 * 0.31) + m * depth * delay_ms * 0.5).max(0.3) * 0.001 * ctx.sr;
                    w += self.dl[c].read(d) * 0.5;
                }
                let w = self.lp[c].lp(w, a);
                self.fb[c] = w;
                let o = x + (w - x) * mix;
                if c == 0 { l[k] = o } else { r[k] = o }
            }
        }
    }
    fn reset(&mut self) {
        self.dl[0].clear();
        self.dl[1].clear();
        self.fb = [0.0; 2];
    }
}

// ---------- Delay ----------
struct Delay {
    dl: [DelayLine; 2],
    t: [f32; 2],
    hp: [OnePole; 2],
    lp: [OnePole; 2],
}
impl Delay {
    fn new(sr: f32) -> Self {
        let n = (sr * 4.2) as usize;
        Delay { dl: [DelayLine::new(n), DelayLine::new(n)], t: [-1.0; 2], hp: [OnePole::default(); 2], lp: [OnePole::default(); 2] }
    }
}
impl FxDsp for Delay {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (mode, sync, tl, tr, offset, fbk, hpf, lpf, mix) = (p[0] as usize, p[1] as usize, p[2], p[3], p[4], p[5], p[6], p[7], p[8]);
        let beats = SYNC_DIVS.get(sync).map(|d| d.1).unwrap_or(0.0);
        let (sl, srt) = if beats > 0.0 {
            let s = beats * 60.0 / ctx.bpm;
            (s, s * (0.5 + offset))
        } else {
            (tl * 0.001, tr * 0.001)
        };
        let target = [(sl * ctx.sr).clamp(2.0, ctx.sr * 4.0), (srt * ctx.sr).clamp(2.0, ctx.sr * 4.0)];
        let ha = onepole_coef(hpf, ctx.sr);
        let la = onepole_coef(lpf, ctx.sr);
        for k in 0..l.len() {
            for c in 0..2 {
                if self.t[c] < 0.0 {
                    self.t[c] = target[c];
                }
                self.t[c] += (target[c] - self.t[c]) * 0.0005;
            }
            let wl = self.dl[0].read(self.t[0]);
            let wr = self.dl[1].read(self.t[1]);
            let fl = self.lp[0].lp(self.hp[0].hp(wl, ha), la) * fbk;
            let fr = self.lp[1].lp(self.hp[1].hp(wr, ha), la) * fbk;
            let (xl, xr) = (l[k], r[k]);
            match mode {
                1 => {
                    // ping-pong : entrée mono à gauche, retour croisé
                    self.dl[0].push(fast_tanh((xl + xr) * 0.5 + fr));
                    self.dl[1].push(fast_tanh(fl));
                }
                2 => {
                    self.dl[0].push(fast_tanh(xl + fl * 0.5 + fr * 0.5));
                    self.dl[1].push(fast_tanh(xr + fr * 0.5 + fl * 0.5));
                }
                _ => {
                    self.dl[0].push(fast_tanh(xl + fl));
                    self.dl[1].push(fast_tanh(xr + fr));
                }
            }
            l[k] = xl + wl * mix;
            r[k] = xr + wr * mix;
            let _ = self.dl[0].read_int(1);
        }
    }
    fn reset(&mut self) {
        self.dl[0].clear();
        self.dl[1].clear();
        self.t = [-1.0; 2];
    }
}

// ---------- Compresseur ----------
struct Comp {
    env: [f32; 3],
    split: [[Svf; 4]; 2],
}
impl Comp {
    fn new(_sr: f32) -> Self {
        Comp { env: [0.0; 3], split: [[Svf::default(); 4]; 2] }
    }
    #[inline]
    fn gain_db(level_db: f32, th: f32, ratio: f32, knee: f32) -> f32 {
        let over = level_db - th;
        if knee > 0.0 && over.abs() < knee * 0.5 {
            let x = over + knee * 0.5;
            (1.0 / ratio - 1.0) * x * x / (2.0 * knee)
        } else if over > 0.0 {
            (1.0 / ratio - 1.0) * over
        } else {
            0.0
        }
    }
}
impl FxDsp for Comp {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (th, ratio, att, rel, knee, gain, mb, mix) = (p[0], p[1], p[2], p[3], p[4], db(p[5]), p[6] > 0.5, p[7]);
        let aa = (-1.0 / (att * 0.001 * ctx.sr)).exp();
        let ra = (-1.0 / (rel * 0.001 * ctx.sr)).exp();
        let g1 = prewarp(120.0, ctx.sr);
        let g2 = prewarp(2500.0, ctx.sr);
        let k = std::f32::consts::SQRT_2;
        for i in 0..l.len() {
            let (xl, xr) = (l[i], r[i]);
            let mut bands = [[0.0f32; 2]; 3];
            let nb = if mb { 3 } else { 1 };
            if mb {
                for c in 0..2 {
                    let x = if c == 0 { xl } else { xr };
                    let lo = self.split[c][0].tick(x, g1, k).lp;
                    let rest = x - lo;
                    let mid = self.split[c][1].tick(rest, g2, k).lp;
                    bands[0][c] = lo;
                    bands[1][c] = mid;
                    bands[2][c] = rest - mid;
                }
            } else {
                bands[0] = [xl, xr];
            }
            let mut yl = 0.0;
            let mut yr = 0.0;
            for b in 0..nb {
                let lvl = bands[b][0].abs().max(bands[b][1].abs());
                let ldb = 20.0 * lvl.max(1e-9).log10();
                let target = Self::gain_db(ldb, th, ratio, knee);
                // enveloppe en dB : attaque quand la réduction augmente
                let e = &mut self.env[b];
                if target < *e { *e = aa * *e + (1.0 - aa) * target } else { *e = ra * *e + (1.0 - ra) * target }
                let g = db(*e);
                yl += bands[b][0] * g;
                yr += bands[b][1] * g;
            }
            l[i] = xl + (yl * gain - xl) * mix;
            r[i] = xr + (yr * gain - xr) * mix;
        }
    }
    fn reset(&mut self) {
        self.env = [0.0; 3];
        self.split = [[Svf::default(); 4]; 2];
    }
}

// ---------- Reverb (FDN 8 lignes) ----------
const FDN_LEN: [f32; 8] = [0.0297, 0.0371, 0.0411, 0.0437, 0.0503, 0.0571, 0.0617, 0.0683];
const DIFF_LEN: [f32; 4] = [0.0047, 0.0036, 0.0127, 0.0093];
struct Reverb {
    pre: DelayLine,
    diff: [DelayLine; 4],
    lines: [DelayLine; 8],
    damp: [OnePole; 8],
    hp: [OnePole; 2],
    ph: f32,
    sr: f32,
}
impl Reverb {
    fn new(sr: f32) -> Self {
        Reverb {
            pre: DelayLine::new((sr * 0.26) as usize),
            diff: std::array::from_fn(|i| DelayLine::new((DIFF_LEN[i] * sr * 1.6) as usize + 8)),
            lines: std::array::from_fn(|i| DelayLine::new((FDN_LEN[i] * sr * 2.6) as usize + 64)),
            damp: [OnePole::default(); 8],
            hp: [OnePole::default(); 2],
            ph: 0.0,
            sr,
        }
    }
}
impl FxDsp for Reverb {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (kind, size, decay, pre_ms, damp, lowcut, width, modd, mix) = (p[0] as usize, p[1], p[2], p[3], p[4], p[5], p[6], p[7], p[8]);
        let sr = self.sr;
        // caractère par type : (échelle de taille, diffusion, brillance, profondeur de modulation)
        let (scale, diff_g, bright, mod_k) = match kind {
            1 => (0.55, 0.75, 1.0, 0.3),  // Plate
            2 => (0.35, 0.6, 0.8, 0.2),   // Room
            3 => (0.8, 0.65, 0.45, 1.0),  // Vintage
            4 => (0.9, 0.7, 1.0, 2.5),    // Nitrous
            5 => (1.3, 0.5, 0.6, 0.6),    // Basin
            _ => (1.0, 0.7, 0.85, 0.5),   // Hall
        };
        let sz = (0.25 + size * 0.75) * scale;
        let mut lens = [0.0f32; 8];
        let mut gains = [0.0f32; 8];
        for i in 0..8 {
            lens[i] = (FDN_LEN[i] * sz * sr).max(8.0);
            gains[i] = 10f32.powf(-3.0 * lens[i] / (decay.max(0.05) * sr));
        }
        let damp_a = onepole_coef((20000.0 * (1.0 - damp * 0.92) * bright).max(500.0), sr);
        let hp_a = onepole_coef(lowcut, sr);
        let pre = (pre_ms * 0.001 * sr).max(1.0);
        let _ = ctx;
        for k in 0..l.len() {
            let (xl, xr) = (l[k], r[k]);
            self.pre.push((xl + xr) * 0.5);
            let mut x = self.pre.read(pre);
            for d in 0..4 {
                let dl = (DIFF_LEN[d] * sr * (0.6 + size * 0.6)).max(4.0);
                let delayed = self.diff[d].read(dl);
                let v = x + delayed * diff_g;
                self.diff[d].push(v);
                x = delayed - v * diff_g;
            }
            self.ph = (self.ph + 0.7 / sr).fract();
            let m = (2.0 * PI * self.ph).sin() * modd * mod_k * 0.0015 * sr;
            let mut o = [0.0f32; 8];
            for i in 0..8 {
                let mm = if i % 3 == 0 { m } else if i % 3 == 1 { -m * 0.7 } else { 0.0 };
                o[i] = self.lines[i].read(lens[i] + mm + 2.0);
            }
            // Hadamard 8×8 (papillons)
            let mut h = o;
            let mut s = 1;
            while s < 8 {
                for i in (0..8).step_by(s * 2) {
                    for j in i..i + s {
                        let (a, b) = (h[j], h[j + s]);
                        h[j] = a + b;
                        h[j + s] = a - b;
                    }
                }
                s *= 2;
            }
            let norm = 1.0 / (8.0f32).sqrt();
            for i in 0..8 {
                let fbv = self.damp[i].lp(h[i] * norm * gains[i], damp_a);
                let inj = if i % 2 == 0 { x } else { -x };
                self.lines[i].push(fbv + inj * 0.35);
            }
            let wl = (o[0] + o[2] + o[4] + o[6]) * 0.5;
            let wr = (o[1] + o[3] + o[5] + o[7]) * 0.5;
            let wl = self.hp[0].hp(wl, hp_a);
            let wr = self.hp[1].hp(wr, hp_a);
            let mid = (wl + wr) * 0.5;
            let side = (wl - wr) * 0.5 * width;
            l[k] = xl * (1.0 - mix) + (mid + side) * mix;
            r[k] = xr * (1.0 - mix) + (mid - side) * mix;
        }
    }
    fn reset(&mut self) {
        self.pre.clear();
        for d in self.diff.iter_mut() {
            d.clear();
        }
        for d in self.lines.iter_mut() {
            d.clear();
        }
        self.damp = [OnePole::default(); 8];
    }
}

// ---------- EQ ----------
struct Eq {
    bq: [[Biquad; 2]; 2],
    last: [f32; 8],
}
impl Eq {
    fn new() -> Self {
        Eq { bq: [[Biquad::default(); 2]; 2], last: [f32::NAN; 8] }
    }
}
impl FxDsp for Eq {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        if p[..8] != self.last[..] {
            self.last.copy_from_slice(&p[..8]);
            let lk = match p[0] as usize { 0 => 0, 1 => 1, _ => 2 };
            let hk = match p[4] as usize { 0 => 3, 1 => 1, _ => 4 };
            for c in 0..2 {
                self.bq[c][0].set(lk, p[1], p[2], p[3], ctx.sr);
                self.bq[c][1].set(hk, p[5], p[6], p[7], ctx.sr);
            }
        }
        for k in 0..l.len() {
            let a = self.bq[0][0].tick(l[k]);
            l[k] = self.bq[0][1].tick(a);
            let b = self.bq[1][0].tick(r[k]);
            r[k] = self.bq[1][1].tick(b);
        }
    }
    fn reset(&mut self) {
        for c in self.bq.iter_mut() {
            for b in c.iter_mut() {
                b.clear();
            }
        }
    }
}

// ---------- Filtre ----------
struct FilterFx {
    f: [Filter; 2],
}
impl FilterFx {
    fn new(sr: f32) -> Self {
        FilterFx { f: [Filter::new(sr), Filter::new(sr)] }
    }
}
impl FxDsp for FilterFx {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], _ctx: &FxCtx) {
        let (kind, cut, res, drive, mix) = (p[0] as usize, p[1], p[2], p[3], p[4]);
        for k in 0..l.len() {
            let yl = self.f[0].tick(l[k], kind, cut, res, drive);
            let yr = self.f[1].tick(r[k], kind, cut, res, drive);
            l[k] += (yl - l[k]) * mix;
            r[k] += (yr - r[k]) * mix;
        }
    }
    fn reset(&mut self) {
        self.f[0].reset();
        self.f[1].reset();
    }
}

// ---------- Bode (décaleur de fréquence) ----------
// Transformée de Hilbert par deux chaînes de passe-tout (coefficients d'Olli Niemitalo)
const HA: [f32; 4] = [0.692_387_8, 0.936_065_4, 0.988_229_5, 0.998_748_8];
const HBC: [f32; 4] = [0.402_192_1, 0.856_171_1, 0.972_290_9, 0.995_288_5];
#[derive(Clone, Copy, Default)]
struct Hilbert {
    xa: [[f32; 2]; 4],
    ya: [[f32; 2]; 4],
    xb: [[f32; 2]; 4],
    yb: [[f32; 2]; 4],
    delay_b: f32,
}
impl Hilbert {
    #[inline]
    fn chain(x: f32, co: &[f32; 4], xs: &mut [[f32; 2]; 4], ys: &mut [[f32; 2]; 4]) -> f32 {
        let mut v = x;
        for i in 0..4 {
            let a2 = co[i] * co[i];
            let y = a2 * (v + ys[i][1]) - xs[i][1];
            xs[i][1] = xs[i][0];
            xs[i][0] = v;
            ys[i][1] = ys[i][0];
            ys[i][0] = y;
            v = y;
        }
        v
    }
    #[inline]
    fn tick(&mut self, x: f32) -> (f32, f32) {
        let re = Self::chain(x, &HA, &mut self.xa, &mut self.ya);
        let im_raw = Self::chain(x, &HBC, &mut self.xb, &mut self.yb);
        let im = self.delay_b;
        self.delay_b = im_raw;
        (re, im)
    }
}
struct Bode {
    h: [Hilbert; 2],
    ph: [f64; 2],
    fb: [f32; 2],
}
impl Bode {
    fn new() -> Self {
        Bode { h: [Hilbert::default(); 2], ph: [0.0; 2], fb: [0.0; 2] }
    }
}
impl FxDsp for Bode {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (shift, spread, fbk, mix) = (p[0], p[1], p[2], p[3]);
        let hz = bode_hz(shift);
        let sp = spread * 50.0;
        for k in 0..l.len() {
            for c in 0..2 {
                let f = hz + if c == 0 { -sp } else { sp };
                self.ph[c] = (self.ph[c] + f as f64 / ctx.sr as f64).rem_euclid(1.0);
                let x = if c == 0 { l[k] } else { r[k] };
                let (re, im) = self.h[c].tick(x + self.fb[c] * fbk);
                let a = 2.0 * std::f64::consts::PI * self.ph[c];
                let y = re * a.cos() as f32 - im * a.sin() as f32;
                self.fb[c] = fast_tanh(y);
                let o = x + (y - x) * mix;
                if c == 0 { l[k] = o } else { r[k] = o }
            }
        }
    }
    fn reset(&mut self) {
        *self = Bode::new();
    }
}

// ---------- Utility ----------
struct Utility {
    lp: [OnePole; 2],
    dc: [OnePole; 2],
}
impl Utility {
    fn new() -> Self {
        Utility { lp: [OnePole::default(); 2], dc: [OnePole::default(); 2] }
    }
}
impl FxDsp for Utility {
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (gain, pan, width, monob, mfreq, inv_l, inv_r, dc) = (db(p[0]), p[1], p[2], p[3] > 0.5, p[4], p[5] > 0.5, p[6] > 0.5, p[7] > 0.5);
        let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let (pl, pr) = (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2);
        let la = onepole_coef(mfreq, ctx.sr);
        let la2 = la; // 2 pôles en cascade
        let dca = onepole_coef(5.0, ctx.sr);
        for k in 0..l.len() {
            let (mut xl, mut xr) = (l[k], r[k]);
            if dc {
                xl = self.dc[0].hp(xl, dca);
                xr = self.dc[1].hp(xr, dca);
            }
            if monob {
                let lo_l = self.lp[0].lp(xl, la);
                let lo_r = self.lp[1].lp(xr, la2);
                let lo = (lo_l + lo_r) * 0.5;
                xl = xl - lo_l + lo;
                xr = xr - lo_r + lo;
            }
            let mid = (xl + xr) * 0.5;
            let side = (xl - xr) * 0.5 * width;
            xl = (mid + side) * gain * pl;
            xr = (mid - side) * gain * pr;
            if inv_l { xl = -xl; }
            if inv_r { xr = -xr; }
            l[k] = xl;
            r[k] = xr;
        }
    }
    fn reset(&mut self) {
        *self = Utility::new();
    }
}

// ---------------------------------------------------------------- effets simples de piste

/// Mode de Distortion pour chaque type de TRACK_DIST_TYPES (Douce, Tube, Dure, Fold).
const DIST_MODE: [f32; 4] = [1.0, 0.0, 2.0, 6.0];

/// Effets simples de piste (les anciens inserts fixes, à l'identique). Un effet au neutre est
/// sauté : il ne colore pas le son. Les effets de Forge qu'ils emploient sont lissés.
struct TrackDist {
    d: Box<dyn FxDsp>,
}
impl FxDsp for TrackDist {
    // type, drive, mix
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        if p[2] > 0.001 {
            let mode = DIST_MODE[(p[0] as usize).min(3)];
            // mode, drive, bias, fmode, ftype, ffreq, fq, mix, out
            self.d.process(&[mode, p[1], 0.0, 0.0, 0.0, 2000.0, 0.2, p[2], 0.0], l, r, ctx);
        }
    }
    fn reset(&mut self) {
        self.d.reset();
    }
}

struct TrackCrush {
    bits: Box<dyn FxDsp>,
    down: Box<dyn FxDsp>,
}
impl FxDsp for TrackCrush {
    // bits, rate
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        if p[0] < 15.5 {
            self.bits.process(&[12.0, (16.0 - p[0]) / 14.0, 0.0, 0.0, 0.0, 2000.0, 0.2, 1.0, 0.0], l, r, ctx);
        }
        if p[1] > 0.001 {
            self.down.process(&[8.0, p[1], 0.0, 0.0, 0.0, 2000.0, 0.2, 1.0, 0.0], l, r, ctx);
        }
    }
    fn reset(&mut self) {
        self.bits.reset();
        self.down.reset();
    }
}

/// Passe-haut (mode 2) ou passe-bas (mode 0) 12 dB/oct.
struct TrackPass {
    f: [Filter; 2],
    hp: bool,
}
impl FxDsp for TrackPass {
    // freq, res
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], _ctx: &FxCtx) {
        let (freq, res) = (p[0], p[1].min(0.95));
        let active = if self.hp { freq > 20.5 } else { freq < 19900.0 };
        if !active {
            return;
        }
        let mode = if self.hp { 2 } else { 0 };
        for k in 0..l.len().min(r.len()) {
            l[k] = self.f[0].tick(l[k], mode, freq, res, 0.0);
            r[k] = self.f[1].tick(r[k], mode, freq, res, 0.0);
        }
    }
    fn reset(&mut self) {
        self.f[0].reset();
        self.f[1].reset();
    }
}

struct TrackEq3 {
    a: Box<dyn FxDsp>,
    b: Box<dyn FxDsp>,
}
impl FxDsp for TrackEq3 {
    // low, mid, high (dB)
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        // ltype, lfreq, lq, lgain, htype, hfreq, hq, hgain
        if p[0].abs() > 0.01 || p[2].abs() > 0.01 {
            self.a.process(&[0.0, 200.0, 0.7, p[0], 0.0, 5000.0, 0.7, p[2]], l, r, ctx);
        }
        if p[1].abs() > 0.01 {
            self.b.process(&[1.0, 1000.0, 0.8, p[1], 0.0, 5000.0, 0.7, 0.0], l, r, ctx);
        }
    }
    fn reset(&mut self) {
        self.a.reset();
        self.b.reset();
    }
}

struct TrackChorus {
    c: Box<dyn FxDsp>,
}
impl FxDsp for TrackChorus {
    // rate, depth, mix
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        if p[2] > 0.001 {
            // rate, delay, depth, feedback, lpf, mix
            self.c.process(&[p[0], 12.0, p[1], 0.1, 8000.0, p[2]], l, r, ctx);
        }
    }
    fn reset(&mut self) {
        self.c.reset();
    }
}

struct TrackComp {
    c: Box<dyn FxDsp>,
}
impl FxDsp for TrackComp {
    // amount
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let a = p[0];
        if a > 0.001 {
            // threshold, ratio, attack, release, knee, gain, multiband, mix
            self.c.process(&[-a * 30.0, 1.5 + a * 6.0, 5.0, 120.0, 6.0, a * 10.0, 0.0, 1.0], l, r, ctx);
        }
    }
    fn reset(&mut self) {
        self.c.reset();
    }
}

/// Compresseur à clé externe : la clé (une autre piste) pilote le gain du signal.
/// Sans clé, il compresse sur son propre signal. Détection crête, genou doux 6 dB.
const SC_KEY_MAX: usize = 256;
struct ScComp {
    key: [[f32; SC_KEY_MAX]; 2],
    key_n: usize,
    has_key: bool,
    /// passe-haut de la clé : état (entrée précédente, sortie) par canal
    hp: [(f32, f32); 2],
    /// réduction de gain courante (dB, ≥ 0)
    gr: f32,
}
impl ScComp {
    fn new() -> ScComp {
        ScComp { key: [[0.0; SC_KEY_MAX]; 2], key_n: 0, has_key: false, hp: [(0.0, 0.0); 2], gr: 0.0 }
    }
}
impl FxDsp for ScComp {
    // threshold, ratio, attack, release, keyhp, makeup, mix
    fn process(&mut self, p: &[f32], l: &mut [f32], r: &mut [f32], ctx: &FxCtx) {
        let (thr, ratio, att, rel, khp, makeup, mix) = (p[0], p[1].max(1.0), p[2], p[3], p[4], p[5], p[6]);
        let sr = ctx.sr.max(1.0);
        let a_att = (-1.0 / (att.max(0.01) * 0.001 * sr)).exp();
        let a_rel = (-1.0 / (rel.max(1.0) * 0.001 * sr)).exp();
        let hp_on = khp > 20.5;
        let c = (-2.0 * std::f32::consts::PI * khp / sr).exp();
        let knee = 6.0f32;
        let slope = 1.0 - 1.0 / ratio;
        let n = l.len().min(r.len());
        for k in 0..n {
            let (xl, xr) = if self.has_key {
                if k < self.key_n { (self.key[0][k], self.key[1][k]) } else { (0.0, 0.0) }
            } else {
                (l[k], r[k])
            };
            let mut d = 0.0f32;
            for (ch, x) in [xl, xr].into_iter().enumerate() {
                let v = if hp_on {
                    let (px, py) = self.hp[ch];
                    let y = c * (py + x - px);
                    self.hp[ch] = (x, y);
                    y
                } else {
                    x
                };
                d = d.max(v.abs());
            }
            let lvl = 20.0 * d.max(1e-9).log10();
            let over = lvl - thr;
            let target = if 2.0 * over <= -knee {
                0.0
            } else if 2.0 * over < knee {
                slope * (over + knee * 0.5) * (over + knee * 0.5) / (2.0 * knee)
            } else {
                slope * over
            };
            let a = if target > self.gr { a_att } else { a_rel };
            self.gr = target + (self.gr - target) * a;
            let g = 10f32.powf((makeup - self.gr) / 20.0);
            let w = 1.0 - mix + mix * g;
            l[k] *= w;
            r[k] *= w;
        }
        // la clé ne vaut que pour ce bloc
        self.has_key = false;
    }
    fn reset(&mut self) {
        self.hp = [(0.0, 0.0); 2];
        self.gr = 0.0;
        self.has_key = false;
    }
    fn set_key(&mut self, key: Option<(&[f32], &[f32])>) {
        match key {
            Some((kl, kr)) => {
                let n = kl.len().min(kr.len()).min(SC_KEY_MAX);
                self.key[0][..n].copy_from_slice(&kl[..n]);
                self.key[1][..n].copy_from_slice(&kr[..n]);
                self.key_n = n;
                self.has_key = true;
            }
            None => self.has_key = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::FX_ALL;
    #[test]
    fn effets_stables() {
        let sr = 48000.0;
        for kind in FX_ALL {
            let slot = FxSlot::new(kind, 1);
            let mut fx = make(kind, sr);
            let ctx = FxCtx { sr, bpm: 128.0, dist_x8: true };
            let mut peak = 0.0f32;
            for b in 0..400 {
                let mut l = [0.0f32; 64];
                let mut r = [0.0f32; 64];
                for k in 0..64 {
                    let t = (b * 64 + k) as f32 / sr;
                    l[k] = (2.0 * PI * 220.0 * t).sin() * 0.5;
                    r[k] = (2.0 * PI * 330.0 * t).sin() * 0.5;
                }
                fx.process(&slot.p, &mut l, &mut r, &ctx);
                for k in 0..64 {
                    assert!(l[k].is_finite() && r[k].is_finite(), "{:?}", kind);
                    peak = peak.max(l[k].abs()).max(r[k].abs());
                }
            }
            assert!(peak > 0.01 && peak < 10.0, "{:?} pic {peak}", kind);
        }
    }

    fn dist_params(mode: usize, drive: f32, mix: f32) -> Vec<f32> {
        let mut pv: Vec<f32> = FxType::Distortion.params().iter().map(|d| d.def).collect();
        pv[0] = mode as f32;
        pv[1] = drive;
        pv[7] = mix;
        pv
    }

    fn sinus(f: f64, a: f64, n: usize, sr: f64) -> Vec<f32> {
        (0..n).map(|i| (a * (2.0 * std::f64::consts::PI * f * i as f64 / sr).sin()) as f32).collect()
    }

    fn rms(x: &[f32]) -> f64 {
        (x.iter().map(|&v| v as f64 * v as f64).sum::<f64>() / x.len() as f64).sqrt()
    }

    #[test]
    fn distortion_niveau_inchange() {
        // sinus grave (100 Hz) : ×4 + ADAA doit donner le même niveau que la courbe appliquée
        // directement (à 100 Hz le repli est négligeable) ; à ±0,1 dB, pour chaque mode continu
        let sr = 48000.0f32;
        let ctx = FxCtx { sr, bpm: 120.0, dist_x8: true };
        for mode in [0usize, 1, 2, 3, 4, 5, 6, 7, 9, 10, 11] {
            for drive in [0.3f32, 1.0] {
                for bias in [0.0f32, 0.4] {
                    let mut pv = dist_params(mode, drive, 1.0);
                    pv[2] = bias;
                    let mut fx = make(FxType::Distortion, sr);
                    let x = sinus(100.0, 0.5, 48000, sr as f64);
                    let (mut l, mut r) = (x.clone(), x.clone());
                    for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
                        fx.process(&pv, cl, cr, &ctx);
                    }
                    let gain = db(drive * 36.0);
                    let comp = 1.0 / (1.0 + drive * 1.5);
                    // continu retiré sur les courbes asymétriques ou avec biais
                    let mut dc = crate::dsp::master::DcBlock::new(sr);
                    let asym = bias != 0.0 || matches!(mode, 3 | 4 | 9 | 10);
                    let refv: Vec<f32> = x
                        .iter()
                        .map(|&v| {
                            let y = Distortion::shape(mode, v * gain, bias, drive) * comp;
                            let yd = dc.tick(y);
                            if asym { yd } else { y }
                        })
                        .collect();
                    if asym {
                        let moy = l[24000..].iter().map(|&v| v as f64).sum::<f64>() / 24000.0;
                        assert!(moy.abs() < 1e-3, "mode {mode} biais {bias} : continu {moy:.5}");
                    }
                    let (a, b) = (rms(&l[24000..]), rms(&refv[24000..]));
                    let ecart = 20.0 * (a / b).log10();
                    assert!(ecart.abs() < 0.1, "mode {mode} drive {drive} biais {bias} : {ecart:.3} dB");
                }
            }
        }
    }

    #[test]
    fn reglage_d_effet_glisse() {
        // Distortion en Mix 0 (gain pur) : sortie −24 → 0 dB d'un coup, au milieu d'un sinus
        // 200 Hz ; la sortie suit un glissement (pas de saut d'un échantillon à l'autre)
        // et atteint exactement la nouvelle valeur.
        let sr = 48000.0f32;
        let ctx = FxCtx { sr, bpm: 120.0, dist_x8: true };
        // (mode Downsample : pas de retard du signal sec)
        let mut pv = dist_params(8, 0.0, 0.0);
        pv[8] = -24.0;
        let mut fx = make(FxType::Distortion, sr);
        let x = sinus(200.0, 0.5, 9600, sr as f64);
        let mut y = x.clone();
        let mut r = x.clone();
        for (i, (cl, cr)) in y.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
            if i == 75 {
                pv[8] = 0.0;
            }
            fx.process(&pv, cl, cr, &ctx);
        }
        let g: Vec<f32> = (4800..9600).map(|k| if x[k].abs() > 0.05 { y[k] / x[k] } else { f32::NAN }).collect();
        let mut prev = f32::NAN;
        for &v in g.iter().filter(|v| v.is_finite()) {
            if prev.is_finite() {
                assert!((v - prev).abs() < 0.06, "saut de gain {prev} -> {v}");
            }
            prev = v;
        }
        assert!((g[g.len() - 10..].iter().filter(|v| v.is_finite()).last().unwrap() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn distortion_mix_sans_peigne() {
        // petit signal (courbe quasi linéaire), mix 50 % : sec et traité alignés → pas de creux
        // (reste ≈ 0,2 dB à 15 kHz : retard de ⅛ d'échantillon et légère pente de l'ADAA)
        let sr = 48000.0f32;
        let ctx = FxCtx { sr, bpm: 120.0, dist_x8: true };
        for f in [1000.0, 9000.0, 15000.0] {
            let pv = dist_params(1, 0.0, 0.5);
            let mut fx = make(FxType::Distortion, sr);
            let x = sinus(f, 0.001, 24000, sr as f64);
            let (mut l, mut r) = (x.clone(), x.clone());
            for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
                fx.process(&pv, cl, cr, &ctx);
            }
            let ecart = 20.0 * (rms(&l[4800..]) / rms(&x[4800..])).log10();
            let tol = if f > 10000.0 { 0.25 } else { 0.1 };
            assert!(ecart.abs() < tol, "{f} Hz : {ecart:.3} dB");
        }
    }
}
