//! Suréchantillonnage ×2 : décimation par un FIR demi-bande à phase linéaire
//! (sinc fenêtré par Kaiser), calculé une fois au démarrage.
//!
//! Gabarit (relatif à la fréquence suréchantillonnée fs2 = 2·sr) :
//! bande passante ≤ 0,2268·fs2 (20 kHz à 44,1 kHz, 21,8 kHz à 48 kHz),
//! bande coupée ≥ 0,2732·fs2 (24,1 kHz à 44,1 kHz, 26,2 kHz à 48 kHz), ≥ 100 dB.
//! Latence : (TAPS − 1) / 2 = 81 échantillons à 2×, soit 40,5 à sr (0,84 ms à 48 kHz).

use std::sync::LazyLock;

pub const TAPS: usize = 163; // 4k + 3 : forme demi-bande
const CENTER: usize = (TAPS - 1) / 2; // 81
const HIST: usize = TAPS - 1;
/// Entrée maximale par appel (échantillons à 2×).
const MAX_IN: usize = 64;
/// Atténuation visée (dB) pour le calcul de la fenêtre de Kaiser.
const ATTEN_DB: f64 = 110.0;

/// Coefficients complets (pour les tests et l'inspection).
pub static COEFS: LazyLock<Vec<f64>> = LazyLock::new(design);
/// Coefficients non nuls hors centre : h[CENTER ± d] pour d = 1, 3, 5, …, CENTER.
static ODD: LazyLock<Vec<f32>> = LazyLock::new(|| (1..=CENTER).step_by(2).map(|d| COEFS[CENTER + d] as f32).collect());

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-12 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

fn design() -> Vec<f64> {
    let beta = 0.1102 * (ATTEN_DB - 8.7);
    let n = (TAPS - 1) as f64;
    let mut h: Vec<f64> = (0..TAPS)
        .map(|i| {
            let m = i as f64 - CENTER as f64;
            let sinc = if m == 0.0 { 0.5 } else { (std::f64::consts::PI * m / 2.0).sin() / (std::f64::consts::PI * m) };
            let r = 2.0 * i as f64 / n - 1.0;
            sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta)
        })
        .collect();
    // forme demi-bande exacte : coefficients pairs hors centre nuls, gain DC = 1
    for (i, c) in h.iter_mut().enumerate() {
        if i != CENTER && (i as i64 - CENTER as i64) % 2 == 0 {
            *c = 0.0;
        }
    }
    let s: f64 = h.iter().sum();
    for c in h.iter_mut() {
        *c /= s;
    }
    h
}

/// Décimateur ×2 pour un canal (état = TAPS − 1 échantillons d'historique).
#[derive(Clone)]
pub struct Decim2 {
    hist: [f32; HIST],
}

impl Default for Decim2 {
    fn default() -> Self {
        Decim2 { hist: [0.0; HIST] }
    }
}

impl Decim2 {
    pub fn reset(&mut self) {
        self.hist = [0.0; HIST];
    }

    /// `x` : 2n échantillons à 2× ; ajoute n échantillons décimés dans `out[..n]`. N'alloue pas.
    #[inline]
    pub fn process_add(&mut self, x: &[f32], out: &mut [f32]) {
        let n2 = x.len().min(MAX_IN) & !1;
        let mut w = [0.0f32; HIST + MAX_IN];
        w[..HIST].copy_from_slice(&self.hist);
        w[HIST..HIST + n2].copy_from_slice(&x[..n2]);
        let odd = &*ODD;
        let hc = COEFS[CENTER] as f32;
        for m in 0..n2 / 2 {
            // dernier échantillon de la paire : t = HIST + 2m + 1 ; centre du filtre en t − CENTER
            let c = HIST + 2 * m + 1 - CENTER;
            let mut acc = hc * w[c];
            for (j, &h) in odd.iter().enumerate() {
                let d = 2 * j + 1;
                acc += h * (w[c - d] + w[c + d]);
            }
            out[m] += acc;
        }
        self.hist.copy_from_slice(&w[n2..n2 + HIST]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustfft::{num_complex::Complex64, FftPlanner};

    /// Réponse en amplitude (dB) du filtre à la fréquence f (relative à fs2).
    fn reponse_db() -> (Vec<f64>, f64) {
        let n = 1 << 16;
        let mut buf: Vec<Complex64> = (0..n).map(|i| Complex64::new(if i < TAPS { COEFS[i] } else { 0.0 }, 0.0)).collect();
        FftPlanner::<f64>::new().plan_fft_forward(n).process(&mut buf);
        (buf[..=n / 2].iter().map(|c| 20.0 * c.norm().max(1e-30).log10()).collect(), n as f64)
    }

    #[test]
    fn demi_bande_au_gabarit() {
        let h = &*COEFS;
        assert!((h.iter().sum::<f64>() - 1.0).abs() < 1e-12, "gain DC");
        for i in 0..TAPS {
            assert!((h[i] - h[TAPS - 1 - i]).abs() < 1e-15, "symétrie");
            if i != CENTER && (i as i64 - CENTER as i64) % 2 == 0 {
                assert_eq!(h[i], 0.0, "coef pair {i}");
            }
        }
        let (db, n) = reponse_db();
        for sr in [44100.0f64, 48000.0] {
            let fs2 = 2.0 * sr;
            for (b, &g) in db.iter().enumerate() {
                let f = b as f64 / n * fs2;
                if f <= 20000.0 {
                    assert!(g.abs() <= 0.01, "{sr} : ondulation {g:.4} dB à {f:.0} Hz");
                }
                if f >= sr - 20000.0 {
                    assert!(g <= -100.0, "{sr} : seulement {g:.1} dB à {f:.0} Hz");
                }
            }
        }
    }

    #[test]
    fn decimation_sinus_et_continuite() {
        // sinus 1 kHz à 96 kHz, rendu par blocs de 32 : sortie = sinus 1 kHz à 48 kHz (retard 40,5)
        let mut d = Decim2::default();
        let x: Vec<f32> = (0..9600).map(|i| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 96000.0).sin() as f32).collect();
        let mut y = vec![0.0f32; 4800];
        for (xc, yc) in x.chunks(32).zip(y.chunks_mut(16)) {
            d.process_add(xc, yc);
        }
        let lat = (TAPS - 1) as f64 / 2.0; // en échantillons à 2×
        let mut e = 0.0f64;
        for m in 200..4800 {
            let t = (2 * m + 1) as f64 - lat;
            let r = (2.0 * std::f64::consts::PI * 1000.0 * t / 96000.0).sin();
            e = e.max((y[m] as f64 - r).abs());
        }
        assert!(e < 1e-4, "écart {e}");
    }
}
