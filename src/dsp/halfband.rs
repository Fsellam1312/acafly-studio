//! Filtres demi-bande FIR (Kaiser) pour le suréchantillonnage ×2 / ×4 d'un effet,
//! échantillon par échantillon : interpolateur `Up2` et décimateur `Down2`.
//! `Os4` enchaîne deux étages (×2 puis ×2) avec une latence entière en échantillons de base.
//! Les coefficients sont calculés à la construction (côté interface) ; `process` n'alloue pas.

use std::sync::Arc;

/// Atténuation visée en bande coupée (dB).
const ATTEN_DB: f64 = 100.0;
/// Bande utile à protéger (Hz).
const AUDIBLE: f64 = 20000.0;

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-14 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

/// Demi-bande à phase linéaire : centre + coefficients impairs.
pub struct Hb {
    /// demi-longueur C = (N − 1) / 2 (impaire)
    pub c: usize,
    center: f32,
    /// h[C + d] pour d = 1, 3, …, C
    odd: Vec<f32>,
}

impl Hb {
    /// `pass` : bord de bande passante relatif à la fréquence haute (< 0,25).
    pub fn design(pass: f64) -> Hb {
        let pass = pass.clamp(0.05, 0.235);
        let dt = 0.5 - 2.0 * pass;
        // marge de 4 dB sur la formule de Kaiser
        let n_min = ((ATTEN_DB + 4.0 - 8.0) / (2.285 * 2.0 * std::f64::consts::PI * dt)).ceil() as usize + 1;
        // forme 4k + 3
        let n = (n_min.max(7) - 3).div_ceil(4) * 4 + 3;
        let c = (n - 1) / 2;
        let beta = 0.1102 * (ATTEN_DB + 4.0 - 8.7);
        let mut h: Vec<f64> = (0..n)
            .map(|i| {
                let m = i as f64 - c as f64;
                let sinc = if m == 0.0 { 0.5 } else { (std::f64::consts::PI * m / 2.0).sin() / (std::f64::consts::PI * m) };
                let r = 2.0 * i as f64 / (n - 1) as f64 - 1.0;
                sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta)
            })
            .collect();
        for (i, v) in h.iter_mut().enumerate() {
            if i != c && (i as i64 - c as i64) % 2 == 0 {
                *v = 0.0;
            }
        }
        let s: f64 = h.iter().sum();
        Hb { c, center: (h[c] / s) as f32, odd: (1..=c).step_by(2).map(|d| (h[c + d] / s) as f32).collect() }
    }

    /// Coefficients complets (tests).
    #[cfg(test)]
    pub fn full(&self) -> Vec<f64> {
        let n = 2 * self.c + 1;
        let mut h = vec![0.0; n];
        h[self.c] = self.center as f64;
        for (j, &v) in self.odd.iter().enumerate() {
            let d = 2 * j + 1;
            h[self.c + d] = v as f64;
            h[self.c - d] = v as f64;
        }
        h
    }
}

/// Historique circulaire lisible d'un bloc (écriture double).
struct Ring {
    buf: Vec<f32>,
    pos: usize,
    m: usize,
}

impl Ring {
    fn new(m: usize) -> Ring {
        Ring { buf: vec![0.0; 2 * m], pos: 0, m }
    }
    #[inline(always)]
    fn push(&mut self, x: f32) {
        self.pos = if self.pos + 1 == self.m { 0 } else { self.pos + 1 };
        self.buf[self.pos] = x;
        self.buf[self.pos + self.m] = x;
    }
    /// Fenêtre du plus ancien (0) au plus récent (m − 1).
    #[inline(always)]
    fn win(&self) -> &[f32] {
        &self.buf[self.pos + 1..self.pos + 1 + self.m]
    }
    fn clear(&mut self) {
        self.buf.iter_mut().for_each(|x| *x = 0.0);
    }
}

/// Interpolateur ×2 (gain 2, latence C échantillons hauts).
pub struct Up2 {
    hb: Arc<Hb>,
    r: Ring,
}

impl Up2 {
    pub fn new(hb: Arc<Hb>) -> Up2 {
        let m = hb.c + 1;
        Up2 { hb, r: Ring::new(m) }
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> [f32; 2] {
        self.r.push(x);
        let w = self.r.win();
        let m1 = w.len() - 1; // w[m1 − k] = x[n − k]
        let c = self.hb.c;
        let mut even = 0.0f32;
        for (j, &h) in self.hb.odd.iter().enumerate() {
            let d = 2 * j + 1;
            even += h * (w[m1 - (c + d) / 2] + w[m1 - (c - d) / 2]);
        }
        let odd = w[m1 - (c - 1) / 2] * (2.0 * self.hb.center);
        [2.0 * even, odd]
    }
    pub fn reset(&mut self) {
        self.r.clear();
    }
}

/// Décimateur ×2 (latence C échantillons hauts).
pub struct Down2 {
    hb: Arc<Hb>,
    r: Ring,
}

impl Down2 {
    pub fn new(hb: Arc<Hb>) -> Down2 {
        // 2C + 2 : le centre tombe sur l'échantillon pair de la paire (latence C entière)
        let m = 2 * hb.c + 2;
        Down2 { hb, r: Ring::new(m) }
    }
    #[inline]
    pub fn process(&mut self, x: [f32; 2]) -> f32 {
        self.r.push(x[0]);
        self.r.push(x[1]);
        let w = self.r.win();
        let c = self.hb.c; // centre : w[c], C + 1 échantillons avant le plus récent
        let mut acc = self.hb.center * w[c];
        for (j, &h) in self.hb.odd.iter().enumerate() {
            let d = 2 * j + 1;
            acc += h * (w[c - d] + w[c + d]);
        }
        acc
    }
    pub fn reset(&mut self) {
        self.r.clear();
    }
}

/// Suréchantillonnage ×4 d'un canal : base → ×2 → ×4 → traitement → ×2 → base.
pub struct Os4 {
    up1: Up2,
    up2: Up2,
    dn2: Down2,
    dn1: Down2,
    /// retard d'un échantillon à ×2 : rend la latence totale entière
    z: f32,
    /// latence totale en échantillons de base
    pub latency: usize,
}

/// Coefficients des deux étages pour une fréquence d'échantillonnage.
pub fn os4_filters(sr: f32) -> (Arc<Hb>, Arc<Hb>) {
    let sr = sr.max(8000.0) as f64;
    (Arc::new(Hb::design(AUDIBLE / (2.0 * sr))), Arc::new(Hb::design(AUDIBLE / (4.0 * sr))))
}

impl Os4 {
    pub fn new(f: &(Arc<Hb>, Arc<Hb>)) -> Os4 {
        let (c1, c2) = (f.0.c, f.1.c);
        // C1 (étage 1 aller + retour, en base) + (2·C2 + 2) / 4 (étage 2 + retard, en base)
        let latency = c1 + (c2 + 1) / 2;
        Os4 { up1: Up2::new(f.0.clone()), up2: Up2::new(f.1.clone()), dn2: Down2::new(f.1.clone()), dn1: Down2::new(f.0.clone()), z: 0.0, latency }
    }

    /// Traite un échantillon : `shape` reçoit les 4 échantillons ×4 dans l'ordre.
    #[inline]
    pub fn process(&mut self, x: f32, mut shape: impl FnMut(f32) -> f32) -> f32 {
        let a = self.up1.process(x);
        let mut mid = [0.0f32; 2];
        for (i, &s) in a.iter().enumerate() {
            let e = self.z;
            self.z = s;
            let b = self.up2.process(e);
            mid[i] = self.dn2.process([shape(b[0]), shape(b[1])]);
        }
        self.dn1.process(mid)
    }

    pub fn reset(&mut self) {
        self.up1.reset();
        self.up2.reset();
        self.dn2.reset();
        self.dn1.reset();
        self.z = 0.0;
    }
}

/// ×8 : un étage ×2 puis un `Os4` conçu à 2·sr.
pub struct Os8 {
    up1: Up2,
    dn1: Down2,
    inner: Os4,
    z: f32,
    pub latency: usize,
}

impl Os8 {
    pub fn new(sr: f32) -> Os8 {
        let a = Arc::new(Hb::design(AUDIBLE / (2.0 * sr.max(8000.0) as f64)));
        let inner = Os4::new(&os4_filters(2.0 * sr));
        // latence (en ×2) : 2·C1 + L4 (+1 si L4 impair)
        let l2 = 2 * a.c + inner.latency + (inner.latency % 2);
        Os8 { up1: Up2::new(a.clone()), dn1: Down2::new(a), inner, z: 0.0, latency: l2 / 2 }
    }
    #[inline]
    pub fn process(&mut self, x: f32, mut shape: impl FnMut(f32) -> f32) -> f32 {
        let a = self.up1.process(x);
        let odd = self.inner.latency % 2 == 1;
        let mut mid = [0.0f32; 2];
        for (i, &s) in a.iter().enumerate() {
            let e = if odd { let e = self.z; self.z = s; e } else { s };
            mid[i] = self.inner.process(e, &mut shape);
        }
        self.dn1.process(mid)
    }
    pub fn reset(&mut self) {
        self.up1.reset();
        self.dn1.reset();
        self.inner.reset();
        self.z = 0.0;
    }
}

// ---------- Demi-bande IIR (deux chaînes de passe-tout du 1er ordre en z²) ----------
// H(z) = ½·[A0(z²) + z⁻¹·A1(z²)], Ai = Π (c + z⁻²)/(1 + c·z⁻²) : demi-bande elliptique
// (Valenzuela & Constantinides). Latence de quelques échantillons, phase non linéaire :
// pour les filtres de voix, où une latence FIR ne serait pas compensable.

/// Nombre maximal de coefficients par chaîne.
const IIR_MAX: usize = 8;

/// Coefficients (croissants) d'un demi-bande elliptique : `tb` = largeur de transition
/// (relative à la fréquence haute), `atten` en dB.
pub fn iir_design(tb: f64, atten: f64) -> Vec<f64> {
    use std::f64::consts::PI;
    let mut k = ((1.0 - 2.0 * tb) * PI / 4.0).tan();
    k *= k;
    let kk = (1.0 - k * k).powf(0.25);
    let e = 0.5 * (1.0 - kk) / (1.0 + kk);
    let e4 = e.powi(4);
    let q = e * (1.0 + e4 * (2.0 + e4 * (15.0 + 150.0 * e4)));
    let ap = 10f64.powf(-atten / 10.0);
    let a = ap / (1.0 - ap);
    let mut order = ((a * a / 16.0).ln() / q.ln()).ceil() as usize;
    if order % 2 == 0 {
        order += 1;
    }
    let order = order.clamp(3, 4 * IIR_MAX + 1);
    let n = (order - 1) / 2;
    (0..n)
        .map(|i| {
            let c = (i + 1) as f64;
            let (mut num, mut j, mut ii) = (0.0, 1.0, 0i32);
            loop {
                let t = q.powi(ii * (ii + 1)) * ((2 * ii + 1) as f64 * c * PI / order as f64).sin() * j;
                num += t;
                j = -j;
                ii += 1;
                if t.abs() < 1e-100 || ii > 100 {
                    break;
                }
            }
            let (mut den, mut j, mut ii) = (0.0, -1.0, 1i32);
            loop {
                let t = q.powi(ii * ii) * ((2 * ii) as f64 * c * PI / order as f64).cos() * j;
                den += t;
                j = -j;
                ii += 1;
                if t.abs() < 1e-100 || ii > 100 {
                    break;
                }
            }
            let ww = num * q.powf(0.25) / (den + 0.5);
            let w2 = ww * ww;
            let x = ((1.0 - w2 * k) * (1.0 - w2 / k)).sqrt() / (1.0 + w2);
            (1.0 - x) / (1.0 + x)
        })
        .collect()
}

/// Chaîne de passe-tout du 1er ordre (à la fréquence basse) : y = c·(x − y₁) + x₁.
#[derive(Clone, Copy, Default)]
struct ApChain {
    c: [f32; IIR_MAX],
    n: usize,
    x1: [f32; IIR_MAX],
    y1: [f32; IIR_MAX],
}

impl ApChain {
    fn new(c: &[f64]) -> ApChain {
        let mut a = ApChain { n: c.len().min(IIR_MAX), ..Default::default() };
        for (i, &v) in c.iter().take(IIR_MAX).enumerate() {
            a.c[i] = v as f32;
        }
        a
    }
    #[inline(always)]
    fn process(&mut self, mut x: f32) -> f32 {
        for i in 0..self.n {
            let y = self.c[i] * (x - self.y1[i]) + self.x1[i];
            self.x1[i] = x;
            self.y1[i] = y;
            x = y;
        }
        x
    }
    fn reset(&mut self) {
        self.x1 = [0.0; IIR_MAX];
        self.y1 = [0.0; IIR_MAX];
    }
}

/// Coefficients des deux chaînes (coefficients pairs → chaîne 0, impairs → chaîne 1).
#[derive(Clone, Copy)]
pub struct IirHb {
    a0: ApChain,
    a1: ApChain,
}

impl IirHb {
    pub fn design(tb: f64, atten: f64) -> IirHb {
        let c = iir_design(tb, atten);
        let even: Vec<f64> = c.iter().step_by(2).copied().collect();
        let odd: Vec<f64> = c.iter().skip(1).step_by(2).copied().collect();
        IirHb { a0: ApChain::new(&even), a1: ApChain::new(&odd) }
    }
    /// Pour un suréchantillonnage ×2 à `sr` : bande passante jusqu'à 20 kHz.
    pub fn for_rate(sr: f32, atten: f64) -> IirHb {
        let pass = (AUDIBLE / (2.0 * sr.max(8000.0) as f64)).min(0.235);
        IirHb::design(0.5 - 2.0 * pass, atten)
    }
}

/// Interpolateur ×2 IIR (gain 2).
#[derive(Clone, Copy)]
pub struct IirUp2 {
    h: IirHb,
}

impl IirUp2 {
    pub fn new(h: IirHb) -> IirUp2 {
        IirUp2 { h }
    }
    #[inline]
    pub fn process(&mut self, x: f32) -> [f32; 2] {
        [self.h.a0.process(x), self.h.a1.process(x)]
    }
    pub fn reset(&mut self) {
        self.h.a0.reset();
        self.h.a1.reset();
    }
}

/// Décimateur ×2 IIR.
#[derive(Clone, Copy)]
pub struct IirDown2 {
    h: IirHb,
    /// échantillon impair précédent (z⁻¹ de la chaîne 1)
    z: f32,
}

impl IirDown2 {
    pub fn new(h: IirHb) -> IirDown2 {
        IirDown2 { h, z: 0.0 }
    }
    #[inline]
    pub fn process(&mut self, x: [f32; 2]) -> f32 {
        let a = self.h.a0.process(x[0]);
        let b = self.h.a1.process(self.z);
        self.z = x[1];
        0.5 * (a + b)
    }
    pub fn reset(&mut self) {
        self.h.a0.reset();
        self.h.a1.reset();
        self.z = 0.0;
    }
}

/// Suréchantillonnage ×4 IIR (deux étages ×2) autour d'un traitement par échantillon :
/// étage 1 conçu pour sr, étage 2 pour 2·sr (transition plus large, moins coûteux).
#[derive(Clone, Copy)]
pub struct IirOs4 {
    up1: IirUp2,
    up2: IirUp2,
    dn2: IirDown2,
    dn1: IirDown2,
}

impl IirOs4 {
    pub fn new(h1: IirHb, h2: IirHb) -> IirOs4 {
        IirOs4 { up1: IirUp2::new(h1), up2: IirUp2::new(h2), dn2: IirDown2::new(h2), dn1: IirDown2::new(h1) }
    }
    /// Filtres des deux étages pour la fréquence `sr` (atténuation `atten` dB).
    pub fn for_rate(sr: f32, atten: f64) -> IirOs4 {
        IirOs4::new(IirHb::for_rate(sr, atten), IirHb::for_rate(2.0 * sr, atten))
    }
    #[inline]
    pub fn process(&mut self, x: f32, mut f: impl FnMut(f32) -> f32) -> f32 {
        let [a, b] = self.up1.process(x);
        let mut m = [0.0f32; 2];
        for (i, v) in [a, b].into_iter().enumerate() {
            let [c, d] = self.up2.process(v);
            let (yc, yd) = (f(c), f(d));
            m[i] = self.dn2.process([yc, yd]);
        }
        self.dn1.process(m)
    }
    /// ×2 seulement (étage 1) : profil Économe.
    #[inline]
    pub fn process2(&mut self, x: f32, mut f: impl FnMut(f32) -> f32) -> f32 {
        let [a, b] = self.up1.process(x);
        self.dn1.process([f(a), f(b)])
    }
    pub fn reset(&mut self) {
        self.up1.reset();
        self.up2.reset();
        self.dn2.reset();
        self.dn1.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::{num_complex::Complex64, FftPlanner};

    fn reponse_db(h: &[f64]) -> Vec<f64> {
        let n = 1 << 15;
        let mut b: Vec<Complex64> = (0..n).map(|i| Complex64::new(*h.get(i).unwrap_or(&0.0), 0.0)).collect();
        FftPlanner::<f64>::new().plan_fft_forward(n).process(&mut b);
        b[..=n / 2].iter().map(|c| 20.0 * c.norm().max(1e-30).log10()).collect()
    }

    #[test]
    fn gabarits_44_et_48() {
        for sr in [44100.0f32, 48000.0] {
            let (a, b) = os4_filters(sr);
            for (hb, fs) in [(&a, 2.0 * sr as f64), (&b, 4.0 * sr as f64)] {
                let db = reponse_db(&hb.full());
                let n = (db.len() - 1) * 2;
                for (k, &g) in db.iter().enumerate() {
                    let f = k as f64 / n as f64 * fs;
                    if f <= 20000.0 {
                        assert!(g.abs() < 0.01, "{sr} fs {fs} : ondulation {g} à {f}");
                    }
                    if f >= fs / 2.0 - 20000.0 {
                        assert!(g < -99.0, "{sr} fs {fs} : {g} dB à {f}");
                    }
                }
            }
        }
    }

    #[test]
    fn os4_identite_retardee() {
        // traitement identité : sortie = entrée retardée de `latency` (sinus 5 kHz)
        for sr in [44100.0f32, 48000.0] {
            let f = os4_filters(sr);
            let mut os = Os4::new(&f);
            let x: Vec<f32> = (0..4000).map(|i| (2.0 * std::f64::consts::PI * 5000.0 * i as f64 / sr as f64).sin() as f32).collect();
            let y: Vec<f32> = x.iter().map(|&v| os.process(v, |s| s)).collect();
            let d = os.latency;
            let e = (500..4000).map(|i| (y[i] - x[i - d]).abs()).fold(0.0f32, f32::max);
            assert!(e < 1e-3, "{sr} : latence {d}, écart {e}");
        }
    }

    /// |H(e^jω)| du demi-bande IIR, ω relatif à la fréquence haute.
    fn iir_mag(h: &IirHb, f: f64) -> f64 {
        use rustfft::num_complex::Complex64 as C;
        let w = 2.0 * std::f64::consts::PI * f;
        let z2 = C::from_polar(1.0, -2.0 * w); // z⁻²
        let z1 = C::from_polar(1.0, -w);
        let chain = |a: &ApChain| {
            let mut p = C::new(1.0, 0.0);
            for i in 0..a.n {
                let c = a.c[i] as f64;
                p *= (z2 + c) / (C::new(1.0, 0.0) + z2 * c);
            }
            p
        };
        ((chain(&h.a0) + z1 * chain(&h.a1)) * 0.5).norm()
    }

    #[test]
    fn iir_demi_bande_au_gabarit() {
        for sr in [44100.0f32, 48000.0] {
            let h = IirHb::for_rate(sr, 90.0);
            let fs = 2.0 * sr as f64;
            let n = h.a0.n + h.a1.n;
            for i in 0..=2000 {
                let f = i as f64 / 4000.0;
                let g = 20.0 * iir_mag(&h, f).max(1e-30).log10();
                if f * fs <= 20000.0 {
                    assert!(g.abs() < 0.01, "{sr} ({n} coefs) : ondulation {g} à {}", f * fs);
                }
                if f * fs >= fs / 2.0 - 20000.0 {
                    assert!(g < -89.0, "{sr} ({n} coefs) : {g} dB à {}", f * fs);
                }
            }
        }
    }

    #[test]
    fn iir_aller_retour() {
        // ×2 puis ÷2 : sinus 3 kHz conservé (amplitude à 0,01 dB près)
        let h = IirHb::for_rate(48000.0, 90.0);
        let (mut u, mut d) = (IirUp2::new(h), IirDown2::new(h));
        let y: Vec<f32> = (0..9600).map(|i| d.process(u.process((2.0 * std::f64::consts::PI * 3000.0 * i as f64 / 48000.0).sin() as f32))).collect();
        let pk = (y[4800..].iter().map(|v| (v * v) as f64).sum::<f64>() / 4800.0 * 2.0).sqrt() as f32;
        assert!((20.0 * pk.log10()).abs() < 0.02, "crête {pk}");
    }

    #[test]
    fn os8_identite_retardee() {
        for sr in [44100.0f32, 48000.0] {
            let mut os = Os8::new(sr);
            let x: Vec<f32> = (0..6000).map(|i| (2.0 * std::f64::consts::PI * 7000.0 * i as f64 / sr as f64).sin() as f32).collect();
            let y: Vec<f32> = x.iter().map(|&v| os.process(v, |s| s)).collect();
            let d = os.latency;
            let e = (1000..6000).map(|i| (y[i] - x[i - d]).abs()).fold(0.0f32, f32::max);
            eprintln!("Os8 {sr} : latence {d} ({:.2} ms)", d as f32 / sr * 1000.0);
            assert!(e < 1e-3, "{sr} : latence {d}, écart {e}");
        }
    }
}
