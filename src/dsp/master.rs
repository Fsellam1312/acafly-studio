//! Sortie : retrait du continu, détection des crêtes réelles (entre les échantillons),
//! limiteur true-peak à anticipation, dither à l'export (mis en forme en 16 bits).

use rustfft::{num_complex::Complex64, FftPlanner};

// ---------------------------------------------------------------- retrait du continu

/// Coupure du retrait du continu (Hz).
pub const DC_HZ: f64 = 5.0;

/// Passe-haut de Butterworth du 2e ordre à 5 Hz, calculé en double précision.
#[derive(Clone, Copy, Debug)]
pub struct DcBlock {
    b0: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl DcBlock {
    pub fn new(sr: f32) -> Self {
        let sr = if sr > 0.0 { sr as f64 } else { 48000.0 };
        let k = (std::f64::consts::PI * DC_HZ / sr).tan();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let n = 1.0 / (1.0 + k / q + k * k);
        DcBlock { b0: n, a1: 2.0 * (k * k - 1.0) * n, a2: (1.0 - k / q + k * k) * n, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        // b = [b0, −2·b0, b0] ; forme transposée II
        let x = x as f64;
        let bx = self.b0 * x;
        let y = bx + self.z1;
        self.z1 = -2.0 * bx - self.a1 * y + self.z2;
        self.z2 = bx - self.a2 * y;
        y as f32
    }
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

// ---------------------------------------------------------------- crêtes réelles

fn bessel_i0(x: f64) -> f64 {
    let y = x * x / 4.0;
    let (mut s, mut t) = (1.0, 1.0);
    for k in 1..200 {
        t *= y / (k * k) as f64;
        s += t;
        if t < s * 1e-17 {
            break;
        }
    }
    s
}

/// Interpolateur polyphase : reconstruit le signal entre les échantillons (×L), avec T points
/// par phase (sinc fenêtré de Kaiser, ≈ 100 dB). Latence : T/2 échantillons.
pub struct Interp {
    l: usize,
    t: usize,
    /// phases 1..L−1, T coefficients chacune (x[n], x[n−1], …)
    coef: Vec<f32>,
    hist: Vec<f32>,
    pos: usize,
}

impl Interp {
    pub fn new(l: usize, t: usize) -> Self {
        let l = l.clamp(2, 32);
        let t = (t.max(4) + 1) & !1;
        // bande de transition d'une fenêtre de Kaiser à ≈ 100 dB sur T points
        let atten = 100.0f64;
        let beta = 0.1102 * (atten - 8.7);
        let df = (atten - 8.0) / (2.285 * 2.0 * std::f64::consts::PI * t as f64);
        let fc = 0.5 - df * 0.5;
        let half = t as f64 / 2.0;
        let mut coef = Vec::with_capacity((l - 1) * t);
        for p in 1..l {
            let frac = p as f64 / l as f64;
            let mut c: Vec<f64> = (0..t)
                .map(|j| {
                    let tau = j as f64 - half + frac;
                    let x = 2.0 * fc * tau;
                    let sinc = if x.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                    let r = (tau / half).clamp(-1.0, 1.0);
                    2.0 * fc * sinc * bessel_i0(beta * (1.0 - r * r).sqrt()) / bessel_i0(beta)
                })
                .collect();
            let s: f64 = c.iter().sum();
            c.iter_mut().for_each(|v| *v /= s);
            coef.extend(c.iter().map(|&v| v as f32));
        }
        Interp { l, t, coef, hist: vec![0.0; 2 * t], pos: 0 }
    }

    pub fn latency(&self) -> usize {
        self.t / 2
    }

    /// Entre x[n] ; rend (x[n − T/2], crête absolue des valeurs reconstruites dans
    /// l'intervalle ]n − T/2, n − T/2 + 1[).
    #[inline]
    pub fn push(&mut self, x: f32) -> (f32, f32) {
        let t = self.t;
        self.pos = (self.pos + t - 1) % t;
        self.hist[self.pos] = x;
        self.hist[self.pos + t] = x;
        let h = &self.hist[self.pos..self.pos + t];
        // valeurs absolues aux points 0..L de l'intervalle (0 et L : les échantillons)
        let mut v = [0.0f32; 33];
        v[0] = h[t / 2].abs();
        v[self.l] = h[t / 2 - 1].abs();
        for (p, c) in self.coef.chunks_exact(t).enumerate() {
            let mut acc = [0.0f32; 8];
            for (hc, cc) in h.chunks_exact(8).zip(c.chunks_exact(8)) {
                for i in 0..8 {
                    acc[i] += hc[i] * cc[i];
                }
            }
            let mut y: f32 = acc.iter().sum();
            for i in (t / 8) * 8..t {
                y += h[i] * c[i];
            }
            v[p + 1] = y.abs();
        }
        // crête affinée par une parabole autour du plus grand point intérieur
        let mut i = 1;
        for k in 2..self.l {
            if v[k] > v[i] {
                i = k;
            }
        }
        let (a, b, c) = (v[i - 1], v[i], v[i + 1]);
        let den = a - 2.0 * b + c;
        let pk = if den < 0.0 && b >= a && b >= c { b - 0.125 * (a - c) * (a - c) / den } else { b };
        (h[t / 2], pk)
    }

    pub fn reset(&mut self) {
        self.hist.iter_mut().for_each(|v| *v = 0.0);
        self.pos = 0;
    }

    pub fn factor(&self) -> usize {
        self.l
    }
}

/// Crête réelle (true peak) d'un enregistrement stéréo, reconstruite à ×16.
pub fn true_peak(l: &[f32], r: &[f32]) -> f32 {
    let mut pk = 0.0f32;
    for ch in [l, r] {
        let mut ip = Interp::new(16, 256);
        let lat = ip.latency();
        for &x in ch.iter().chain(std::iter::repeat(&0.0f32).take(lat + 1)) {
            let (c, p) = ip.push(x);
            pk = pk.max(c.abs()).max(p);
        }
    }
    pk
}

// ---------------------------------------------------------------- limiteur

/// Anticipation du limiteur (s) : durée de la descente du gain avant une crête.
const LIM_ANTICIP_S: f32 = 0.002;
/// Marge interne sous le plafond (dB).
const LIM_MARGE_DB: f32 = 0.02;
/// Relâchement : 50 ms quand la limitation est brève, jusqu'à 500 ms quand elle dure.
const LIM_REL_COURT_S: f32 = 0.05;
const LIM_REL_LONG_S: f32 = 0.5;

/// Limiteur stéréo lié, à crêtes réelles (×8) et anticipation : le gain descend
/// linéairement pendant l'anticipation, puis remonte en douceur (relâchement qui s'allonge
/// quand la limitation dure). Garantie : gain ≤ gain requis à chaque crête.
pub struct Limiter {
    sr: f32,
    ip: [Interp; 2],
    w: usize,
    delay: [Vec<f32>; 2],
    dpos: usize,
    prev_pk: f32,
    // minimum glissant (file monotone, capacité w + 1)
    dq_v: Vec<f32>,
    dq_i: Vec<u64>,
    dq_h: usize,
    dq_n: usize,
    n: u64,
    env: f32,
    sus: f32,
    boxb: Vec<f32>,
    bpos: usize,
    bsum: f64,
}

impl Limiter {
    pub fn new(sr: f32) -> Self {
        let sr = if sr > 0.0 { sr } else { 48000.0 };
        let ip = [Interp::new(8, 256), Interp::new(8, 256)];
        let w = ((LIM_ANTICIP_S * sr).round() as usize).max(8);
        let dl = ip[0].latency() + w;
        Limiter {
            sr,
            ip,
            w,
            delay: [vec![0.0; dl], vec![0.0; dl]],
            dpos: 0,
            prev_pk: 0.0,
            dq_v: vec![0.0; w + 1],
            dq_i: vec![0; w + 1],
            dq_h: 0,
            dq_n: 0,
            n: 0,
            env: 1.0,
            sus: 0.0,
            boxb: vec![1.0; w],
            bpos: 0,
            bsum: w as f64,
        }
    }

    /// Latence totale (échantillons).
    pub fn latency(&self) -> usize {
        self.delay[0].len() - 1
    }

    pub fn reset(&mut self) {
        for i in self.ip.iter_mut() {
            i.reset();
        }
        for d in self.delay.iter_mut() {
            d.iter_mut().for_each(|v| *v = 0.0);
        }
        self.dpos = 0;
        self.prev_pk = 0.0;
        self.dq_h = 0;
        self.dq_n = 0;
        self.n = 0;
        self.env = 1.0;
        self.sus = 0.0;
        self.boxb.iter_mut().for_each(|v| *v = 1.0);
        self.bpos = 0;
        self.bsum = self.w as f64;
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], ceiling_db: f32) {
        let ceil = 10f32.powf((ceiling_db - LIM_MARGE_DB) / 20.0);
        let a_sus = 1.0 - (-1.0 / self.sr).exp();
        let cap = self.w + 1;
        let dl = self.delay[0].len();
        for k in 0..l.len().min(r.len()) {
            let (xl, xr) = (l[k], r[k]);
            // crête autour de l'échantillon m = n − T/2 : lui-même et les deux intervalles voisins
            let (cl, pl) = self.ip[0].push(xl);
            let (cr, pr) = self.ip[1].push(xr);
            let pk_now = pl.max(pr);
            let pk = cl.abs().max(cr.abs()).max(pk_now).max(self.prev_pk);
            self.prev_pk = pk_now;
            let g = if pk > ceil { ceil / pk } else { 1.0 };
            // minimum glissant sur w
            let m = self.n;
            while self.dq_n > 0 && self.dq_v[(self.dq_h + self.dq_n - 1) % cap] >= g {
                self.dq_n -= 1;
            }
            let t = (self.dq_h + self.dq_n) % cap;
            self.dq_v[t] = g;
            self.dq_i[t] = m;
            self.dq_n += 1;
            while self.dq_i[self.dq_h] + (self.w as u64) <= m {
                self.dq_h = (self.dq_h + 1) % cap;
                self.dq_n -= 1;
            }
            let minw = self.dq_v[self.dq_h];
            self.n += 1;
            // relâchement (jamais au-dessus du minimum : la garantie est conservée)
            self.sus += ((if minw < 0.97 { 1.0 } else { 0.0 }) - self.sus) * a_sus;
            if minw <= self.env {
                self.env = minw;
            } else {
                let tau = LIM_REL_COURT_S + (LIM_REL_LONG_S - LIM_REL_COURT_S) * self.sus;
                let a = 1.0 - (-1.0 / (tau * self.sr)).exp();
                self.env = (self.env + (minw - self.env) * a).min(minw);
            }
            // moyenne glissante sur w : descente linéaire pendant l'anticipation
            self.bsum += self.env as f64 - self.boxb[self.bpos] as f64;
            self.boxb[self.bpos] = self.env;
            self.bpos = (self.bpos + 1) % self.w;
            if self.bpos == 0 {
                self.bsum = self.boxb.iter().map(|&v| v as f64).sum();
            }
            let s = (self.bsum / self.w as f64) as f32;
            // signal retardé de T/2 + w − 1
            let rd = (self.dpos + 1) % dl;
            let (ol, or) = (self.delay[0][rd], self.delay[1][rd]);
            self.delay[0][self.dpos] = xl;
            self.delay[1][self.dpos] = xr;
            self.dpos = rd;
            l[k] = ol * s;
            r[k] = or * s;
        }
    }
}

// ---------------------------------------------------------------- dither

/// Seuil d'audition absolu (Terhardt), en dB SPL ; f en Hz.
fn ath_db(f: f64) -> f64 {
    let k = (f / 1000.0).max(0.02);
    3.64 * k.powf(-0.8) - 6.5 * (-0.6 * (k - 3.3) * (k - 3.3)).exp() + 1e-3 * k.powi(4)
}

/// Écart maximal entre le creux et le plateau du bruit mis en forme (dB).
const NS_PLAGE_DB: f64 = 30.0;
/// Coefficients du filtre de mise en forme.
pub const NS_TAPS: usize = 32;

/// Filtre de mise en forme du bruit (h[0] = 1), propre à la fréquence d'échantillonnage :
/// spectre du bruit ∝ seuil d'audition (plat sous 1 kHz, plafonné à +30 dB au-dessus du
/// creux), phase minimale par le cepstre (moyenne log nulle : Gerzon-Craven).
pub fn shaping_filter(sr: u32) -> Vec<f64> {
    let m = 16384usize;
    let sr = sr.max(8000) as f64;
    let lo = (0..=m / 2).map(|k| ath_db((k as f64 * sr / m as f64).max(1000.0))).fold(f64::MAX, f64::min);
    let mut lg: Vec<f64> = (0..m)
        .map(|k| {
            let kk = if k <= m / 2 { k } else { m - k };
            let f = (kk as f64 * sr / m as f64).max(1000.0);
            let db = ath_db(f).min(lo + NS_PLAGE_DB);
            db / 20.0 * std::f64::consts::LN_10 // ln|H|
        })
        .collect();
    let mean = lg.iter().sum::<f64>() / m as f64;
    lg.iter_mut().for_each(|v| *v -= mean);
    let mut pl = FftPlanner::<f64>::new();
    let fwd = pl.plan_fft_forward(m);
    let inv = pl.plan_fft_inverse(m);
    let mut c: Vec<Complex64> = lg.iter().map(|&v| Complex64::new(v, 0.0)).collect();
    inv.process(&mut c);
    let mut cm = vec![Complex64::new(0.0, 0.0); m];
    cm[0] = Complex64::new(c[0].re / m as f64, 0.0);
    for k in 1..m / 2 {
        cm[k] = Complex64::new(2.0 * c[k].re / m as f64, 0.0);
    }
    cm[m / 2] = Complex64::new(c[m / 2].re / m as f64, 0.0);
    fwd.process(&mut cm);
    for v in cm.iter_mut() {
        *v = v.exp();
    }
    inv.process(&mut cm);
    let mut h: Vec<f64> = cm.iter().take(NS_TAPS).map(|v| v.re / m as f64).collect();
    // fin adoucie (demi-Hann sur le dernier quart)
    let q = NS_TAPS / 4;
    for i in 0..q {
        let w = 0.5 + 0.5 * (std::f64::consts::PI * (i + 1) as f64 / (q + 1) as f64).cos();
        h[NS_TAPS - q + i] *= w;
    }
    h[0] = 1.0;
    h
}

/// Quantification avec dither TPDF (±1 LSB), mis en forme si `shaped`.
pub struct Dither {
    scale: f64,
    lo: f64,
    hi: f64,
    h: Vec<f64>,
    e: [Vec<f64>; 2],
    pos: [usize; 2],
    rng: u64,
}

impl Dither {
    pub fn new(bits: u32, sr: u32, shaped: bool) -> Self {
        let scale = ((1u64 << (bits - 1)) - 1) as f64;
        let h = if shaped { shaping_filter(sr) } else { vec![1.0] };
        let n = h.len();
        Dither { scale, lo: -scale - 1.0, hi: scale, h, e: [vec![0.0; n], vec![0.0; n]], pos: [0; 2], rng: 0x9E37_79B9_7F4A_7C15 }
    }

    #[inline]
    fn uni(&mut self) -> f64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Échantillon quantifié (entier signé) du canal `ch`.
    #[inline]
    pub fn q(&mut self, x: f32, ch: usize) -> i32 {
        let n = self.h.len();
        let e = &self.e[ch];
        let p = self.pos[ch];
        let mut fb = 0.0;
        for k in 1..n {
            fb += self.h[k] * e[(p + n - k) % n];
        }
        let v = x as f64 * self.scale + fb;
        let d = self.uni() - self.uni();
        let q = (v + d).round();
        // erreur prise avant l'écrêtage : la boucle reste bornée même si le signal sature
        let err = (q - v).clamp(-2.0, 2.0);
        self.e[ch][p] = err;
        self.pos[ch] = (p + 1) % n;
        q.clamp(self.lo, self.hi) as i32
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    #[test]
    fn continu_retire() {
        let sr = 48000.0;
        let mut d = DcBlock::new(sr);
        let mut y = 0.0;
        for _ in 0..(sr as usize) {
            y = d.tick(0.5);
        }
        assert!(y.abs() < 1e-6, "reste {y}");
        // 40 Hz traverse (gain > −0,1 dB)
        let mut d = DcBlock::new(sr);
        let mut pk = 0.0f32;
        for i in 0..96000 {
            let v = d.tick((2.0 * PI * 40.0 * i as f64 / sr as f64).sin() as f32);
            if i > 48000 {
                pk = pk.max(v.abs());
            }
        }
        assert!(pk > 10f32.powf(-0.1 / 20.0), "40 Hz : {pk}");
    }

    #[test]
    fn interp_reconstruit() {
        // sinus à fs/4 déphasé de 45° : échantillons à 0,707, vraie crête 1
        let mut ip = Interp::new(8, 128);
        let mut pk = 0.0f32;
        let mut spk = 0.0f32;
        for n in 0..4000 {
            let x = (PI / 2.0 * n as f64 + PI / 4.0).sin() as f32;
            let (c, p) = ip.push(x);
            if n > 1000 {
                pk = pk.max(p).max(c.abs());
                spk = spk.max(c.abs());
            }
        }
        assert!((spk - 0.7071).abs() < 1e-3);
        assert!((pk - 1.0).abs() < 0.01, "crête {pk}");
        assert!((true_peak(&[0.0, 0.5, -0.25], &[0.0; 3]) - 0.5).abs() < 0.1);
    }

    fn sig(n: usize, sr: f64, a: f64) -> (Vec<f32>, Vec<f32>) {
        let mut rng = 12345u64;
        let mut rnd = || {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (rng >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
        };
        let l: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                let env = if (i / 4800) % 3 == 0 { 2.0 } else { 0.6 };
                (a * env * (0.5 * (2.0 * PI * sr / 4.0 * t + PI / 4.0).sin() + 0.3 * (2.0 * PI * 55.0 * t).sin() + 0.2 * rnd())) as f32
            })
            .collect();
        let r: Vec<f32> = l.iter().enumerate().map(|(i, v)| v * 0.8 + 0.1 * ((i as f32) * 0.37).sin()).collect();
        (l, r)
    }

    #[test]
    fn limiteur_sous_le_plafond() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            let (mut l, mut r) = sig(sr as usize * 2, sr as f64, 1.4);
            let mut lim = Limiter::new(sr);
            for (cl, cr) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
                lim.process(cl, cr, -1.0);
            }
            // référence plus fine que le détecteur : ×32
            let mut tpv = 0.0f32;
            for ch in [&l, &r] {
                let mut ip = Interp::new(32, 256);
                for &x in ch.iter().chain(std::iter::repeat(&0.0f32).take(200)) {
                    let (c, p) = ip.push(x);
                    tpv = tpv.max(c.abs()).max(p);
                }
            }
            let tp = 20.0 * tpv.log10();
            assert!(tp <= -1.0 + 1e-3, "{sr} Hz : crête réelle {tp:.4} dBTP");
            assert!(tp > -1.6, "{sr} Hz : limite trop fort ({tp:.3} dBTP)");
        }
    }

    /// Coût du limiteur : `cargo test --release cpu_limiteur -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cpu_limiteur() {
        let sr = 48000.0;
        let (mut l, mut r) = sig(sr as usize * 10, sr as f64, 1.4);
        let mut lim = Limiter::new(sr);
        let t = std::time::Instant::now();
        for (cl, cr) in l.chunks_mut(64).zip(r.chunks_mut(64)) {
            lim.process(cl, cr, -1.0);
        }
        let s = t.elapsed().as_secs_f64();
        println!("limiteur : 10 s en {:.3} s, soit {:.1} % d un coeur ({:.0}x temps réel)", s, s * 10.0, 10.0 / s);
    }

    #[test]
    fn limiteur_transparent_sous_le_plafond() {
        let sr = 48000.0;
        let (l0, r0) = sig(48000, sr as f64, 0.3);
        assert!(true_peak(&l0, &r0) < 0.8);
        let (mut l, mut r) = (l0.clone(), r0.clone());
        let mut lim = Limiter::new(sr);
        lim.process(&mut l, &mut r, -1.0);
        let d = lim.latency();
        for i in d..l.len() {
            assert_eq!(l[i], l0[i - d]);
            assert_eq!(r[i], r0[i - d]);
        }
    }

    /// Part d'énergie de l'erreur de quantification, pondérée par l'inverse du seuil d'audition.
    fn bruit_pondere(sr: u32, shaped: bool) -> (f64, Vec<f64>) {
        let n = 1 << 16;
        let mut d = Dither::new(16, sr, shaped);
        let s = d.scale();
        let x: Vec<f32> = (0..n).map(|i| (0.3 * (2.0 * PI * 997.0 * i as f64 / sr as f64).sin()) as f32).collect();
        let mut err: Vec<Complex64> = Vec::with_capacity(n);
        for (i, &v) in x.iter().enumerate() {
            let q = d.q(v, 0);
            let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
            err.push(Complex64::new((q as f64 / s - v as f64) * w, 0.0));
        }
        FftPlanner::<f64>::new().plan_fft_forward(n).process(&mut err);
        let p: Vec<f64> = err[..n / 2].iter().map(|c| c.norm_sqr()).collect();
        let mut tot = 0.0;
        for (k, v) in p.iter().enumerate().skip(1) {
            let f = k as f64 * sr as f64 / n as f64;
            if f <= 20000.0 {
                tot += v * 10f64.powf(-ath_db(f) / 10.0);
            }
        }
        (10.0 * tot.log10(), p)
    }

    #[test]
    fn dither_mis_en_forme() {
        for sr in [44100u32, 48000, 96000] {
            let h = shaping_filter(sr);
            assert_eq!(h[0], 1.0);
            let gain: f64 = h.iter().map(|v| v * v).sum();
            let (plat, _) = bruit_pondere(sr, false);
            let (forme, p) = bruit_pondere(sr, true);
            let bande = |a: f64, b: f64| {
                let n = p.len() * 2;
                let (ka, kb) = ((a / sr as f64 * n as f64) as usize, (b / sr as f64 * n as f64) as usize);
                10.0 * (p[ka..kb].iter().sum::<f64>() / (kb - ka) as f64).log10()
            };
            let creux = bande(2500.0, 4500.0);
            let haut = bande(17000.0, 19000.0);
            println!("{sr} Hz : bruit pondéré {plat:.1} → {forme:.1} dB ; creux/haut {creux:.1}/{haut:.1} ; puissance ×{gain:.1}");
            assert!(forme < plat - 8.0, "{sr} Hz : gain pondéré insuffisant ({plat:.1} → {forme:.1})");
            assert!(haut > creux + 15.0);
        }
    }

    #[test]
    fn dither_lineaire_et_stable() {
        let sr = 44100u32;
        // sinus à −100 dBFS (0,33 LSB) : il reste dans le spectre, sans harmoniques
        let n = 1 << 17;
        let mut d = Dither::new(16, sr, true);
        let s = d.scale();
        let f0 = 1000.0 * n as f64 / sr as f64;
        let f0 = f0.round() * sr as f64 / n as f64;
        let mut b: Vec<Complex64> = (0..n)
            .map(|i| {
                let x = (10f64.powf(-100.0 / 20.0) * (2.0 * PI * f0 * i as f64 / sr as f64).sin()) as f32;
                let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
                Complex64::new(d.q(x, 0) as f64 / s * w, 0.0)
            })
            .collect();
        FftPlanner::<f64>::new().plan_fft_forward(n).process(&mut b);
        let k0 = (f0 * n as f64 / sr as f64).round() as usize;
        let lv = |k: usize| 10.0 * (b[k - 1].norm_sqr() + b[k].norm_sqr() + b[k + 1].norm_sqr()).log10();
        let floor = {
            let v: Vec<f64> = (k0 + 20..k0 + 400).map(|k| b[k].norm_sqr()).collect();
            10.0 * (3.0 * v.iter().sum::<f64>() / v.len() as f64).log10()
        };
        assert!(lv(k0) > floor + 20.0, "signal noyé : {:.1} / {floor:.1}", lv(k0));
        for h in [2, 3] {
            assert!(lv(k0 * h) < floor + 10.0, "harmonique {h} : {:.1} / {floor:.1}", lv(k0 * h));
        }
        // carré à +6 dB : saturé proprement, boucle bornée
        let mut d = Dither::new(16, sr, true);
        for i in 0..20000 {
            let x = if (i / 50) % 2 == 0 { 2.0 } else { -2.0 };
            let q = d.q(x, 1);
            assert!(q == 32767 || q == -32768, "{i}: {q}");
        }
        assert!(d.e[1].iter().all(|v| v.abs() <= 2.0));
        let q = d.q(0.0, 1);
        assert!(q.abs() < 200, "reprise après saturation : {q}");
    }
}
