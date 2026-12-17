//! Filtres : SVF ZDF (Simper), ladder ZDF (TPT), diode, comb, formant, phaser, bitcrush.
//! Un `Filter` est mono : la voix en utilise un par canal.

use std::f32::consts::PI;

#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    // Approximation de Padé, précise et bornée
    let x = x.clamp(-4.97, 4.97);
    let x2 = x * x;
    x * (27.0 + x2) / (27.0 + 9.0 * x2)
}

/// tan(π·fc/sr), borné sous Nyquist
#[inline]
pub fn prewarp(fc: f32, sr: f32) -> f32 {
    (PI * fc / sr).min(1.55).tan()
}

#[derive(Clone, Copy, Default)]
pub struct Svf {
    ic1: f32,
    ic2: f32,
}
pub struct SvfOut {
    pub lp: f32,
    pub bp: f32,
    pub hp: f32,
}
impl Svf {
    #[inline]
    pub fn tick(&mut self, x: f32, g: f32, k: f32) -> SvfOut {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        SvfOut { lp: v2, bp: v1, hp: x - k * v1 - v2 }
    }
    pub fn reset(&mut self) {
        self.ic1 = 0.0;
        self.ic2 = 0.0;
    }
}

#[derive(Clone, Copy, Default)]
struct OnePoleTpt {
    s: f32,
}
impl OnePoleTpt {
    #[inline]
    fn lp(&mut self, x: f32, big_g: f32) -> f32 {
        let v = (x - self.s) * big_g;
        let y = v + self.s;
        self.s = y + v;
        y
    }
}

#[derive(Clone)]
pub struct Filter {
    svf: [Svf; 3],
    ladder: [OnePoleTpt; 4],
    comb: Vec<f32>,
    comb_pos: usize,
    ap: [f32; 4],
    ph_fb: f32,
    crush_hold: f32,
    crush_phase: f32,
    g_smooth: f32,
    g_target: f32,
    last_fc: f32,
    pub sr: f32,
}

impl Filter {
    pub fn new(sr: f32) -> Self {
        Filter {
            svf: [Svf::default(); 3],
            ladder: [OnePoleTpt::default(); 4],
            // dimensionné pour le mode ×2 (le retard en échantillons double)
            // dimensionné pour le ×4 des filtres de voix
            comb: vec![0.0; (4.0 * sr / 15.0) as usize + 4],
            comb_pos: 0,
            ap: [0.0; 4],
            ph_fb: 0.0,
            crush_hold: 0.0,
            crush_phase: 0.0,
            g_smooth: -1.0,
            g_target: 0.0,
            last_fc: -1.0,
            sr,
        }
    }
    /// Change la fréquence de travail (mode ×2 de la voix) : coefficients recalculés.
    pub fn set_rate(&mut self, sr: f32) {
        if sr != self.sr {
            self.sr = sr;
            self.last_fc = -1.0;
            self.g_smooth = -1.0;
        }
    }

    pub fn reset(&mut self) {
        for s in self.svf.iter_mut() {
            s.reset();
        }
        self.ladder = [OnePoleTpt::default(); 4];
        self.comb.iter_mut().for_each(|x| *x = 0.0);
        self.ap = [0.0; 4];
        self.ph_fb = 0.0;
        self.g_smooth = -1.0;
    }

    /// Traite un échantillon. `cutoff` en Hz, `res` 0..1, `drive` 0..1, `kind` = index de FILTER_TYPES.
    #[inline]
    pub fn tick(&mut self, x: f32, kind: usize, cutoff: f32, res: f32, drive: f32) -> f32 {
        let sr = self.sr;
        let fc = cutoff.clamp(8.0, sr * 0.49);
        if fc != self.last_fc {
            self.last_fc = fc;
            self.g_target = prewarp(fc, sr);
        }
        let g_target = self.g_target;
        // lissage du coefficient (anti-zipper)
        if self.g_smooth < 0.0 {
            self.g_smooth = g_target;
        } else {
            self.g_smooth += (g_target - self.g_smooth) * 0.25;
        }
        let g = self.g_smooth;
        let x = if drive > 0.001 { fast_tanh(x * (1.0 + drive * 8.0)) / (1.0 + drive * 1.5) } else { x };
        let k = 2.0 - 1.97 * res.clamp(0.0, 1.0);
        match kind {
            0 => self.svf[0].tick(x, g, k).lp,
            1 => { let a = self.svf[0].tick(x, g, std::f32::consts::SQRT_2).lp; self.svf[1].tick(a, g, k).lp }
            2 => self.svf[0].tick(x, g, k).hp,
            3 => { let a = self.svf[0].tick(x, g, std::f32::consts::SQRT_2).hp; self.svf[1].tick(a, g, k).hp }
            4 => self.svf[0].tick(x, g, k).bp * k,
            5 => { let a = self.svf[0].tick(x, g, std::f32::consts::SQRT_2).bp * std::f32::consts::SQRT_2; self.svf[1].tick(a, g, k).bp * k }
            6 => { let o = self.svf[0].tick(x, g, k); o.lp + o.hp }
            7 => { let o = self.svf[0].tick(x, g, k); o.lp - o.hp }
            8 => { let o = self.svf[0].tick(x, g, k); o.lp + o.hp - k * o.bp }
            9 | 10 | 11 => self.ladder(x, g, res, kind),
            12 | 13 => self.comb(x, fc, res, kind == 12),
            14 => self.formant(x, cutoff, res),
            15 => self.phaser(x, fc, res),
            16 => self.crush(x, fc, res, g, k),
            _ => x,
        }
    }

    #[inline]
    fn ladder(&mut self, x: f32, g: f32, res: f32, kind: usize) -> f32 {
        let big_g = g / (1.0 + g);
        let beta = 1.0 / (1.0 + g);
        let kfb = res.clamp(0.0, 1.0) * 4.0;
        let s = &self.ladder;
        let g2 = big_g * big_g;
        let g3 = g2 * big_g;
        let g4 = g3 * big_g;
        let sigma = g3 * beta * s[0].s + g2 * beta * s[1].s + big_g * beta * s[2].s + beta * s[3].s;
        // compensation de la perte de basses quand la résonance monte
        let xin = x * (1.0 + kfb * 0.5);
        let mut u = (xin - kfb * sigma) / (1.0 + kfb * g4);
        u = if kind == 11 { fast_tanh(u * 1.2 + 0.15) - 0.149 } else { fast_tanh(u) };
        let y1 = self.ladder[0].lp(u, big_g);
        let y2 = self.ladder[1].lp(y1, big_g);
        if kind == 10 {
            // 12 dB : 2 étages, les autres continuent à tourner pour garder l'état cohérent
            let y3 = self.ladder[2].lp(y2, big_g);
            let _ = self.ladder[3].lp(y3, big_g);
            return y2;
        }
        let y3 = self.ladder[2].lp(y2, big_g);
        self.ladder[3].lp(y3, big_g)
    }

    #[inline]
    fn comb(&mut self, x: f32, fc: f32, res: f32, positive: bool) -> f32 {
        let len = self.comb.len();
        let d = (self.sr / fc.max(20.0)).min((len - 2) as f32);
        let rp = self.comb_pos as f32 - d + len as f32;
        let i0 = rp as usize % len;
        let i1 = (i0 + 1) % len;
        let t = rp - rp.floor();
        let delayed = self.comb[i0] + (self.comb[i1] - self.comb[i0]) * t;
        let fb = res.clamp(0.0, 1.0) * 0.97 * if positive { 1.0 } else { -1.0 };
        let y = x + fb * delayed;
        self.comb[self.comb_pos] = fast_tanh(y);
        self.comb_pos = (self.comb_pos + 1) % len;
        y * 0.5
    }

    #[inline]
    fn formant(&mut self, x: f32, cutoff: f32, res: f32) -> f32 {
        // cutoff (20..20000, log) → morph de voyelle A-E-I-O-U
        let n = ((cutoff.max(20.0) / 20.0).ln() / (1000.0f32).ln()).clamp(0.0, 1.0) * 4.0;
        const V: [[f32; 3]; 5] = [[800.0, 1150.0, 2900.0], [400.0, 1600.0, 2700.0], [270.0, 2300.0, 3000.0], [450.0, 800.0, 2830.0], [325.0, 700.0, 2530.0]];
        let a = n.floor() as usize;
        let b = (a + 1).min(4);
        let t = n - a as f32;
        let k = 0.6 - 0.5 * res;
        let mut y = 0.0;
        for j in 0..3 {
            let f = V[a][j] + (V[b][j] - V[a][j]) * t;
            let g = prewarp(f, self.sr);
            y += self.svf[j].tick(x, g, k).bp * k * [1.0, 0.7, 0.4][j];
        }
        y * 1.5
    }

    #[inline]
    fn phaser(&mut self, x: f32, fc: f32, res: f32) -> f32 {
        let w = (PI * fc / self.sr).min(1.5);
        let c = (1.0 - w.tan().min(50.0)) / (1.0 + w.tan().min(50.0));
        let mut y = x + self.ph_fb * res * 0.9;
        for i in 0..4 {
            let out = c * y + self.ap[i];
            self.ap[i] = y - c * out;
            y = out;
        }
        self.ph_fb = fast_tanh(y);
        (x + y) * 0.5
    }

    #[inline]
    fn crush(&mut self, x: f32, fc: f32, res: f32, g: f32, k: f32) -> f32 {
        // échantillonnage-blocage à `fc`, puis passe-bas
        self.crush_phase += fc / self.sr;
        if self.crush_phase >= 1.0 {
            self.crush_phase -= 1.0;
            let bits = 2.0 + (1.0 - res) * 14.0;
            let q = (2.0f32).powf(bits);
            self.crush_hold = (x * q).round() / q;
        }
        self.svf[0].tick(self.crush_hold, g.min(prewarp(self.sr * 0.45, self.sr)), k.max(1.0)).lp
    }

    /// Réponse en amplitude approximative (pour l'affichage), en dB.
    pub fn response_db(kind: usize, cutoff: f32, res: f32, f: f32, sr: f32) -> f32 {
        let k = (2.0 - 1.97 * res) as f64;
        let w = 2.0 * std::f64::consts::PI * f as f64 / sr as f64;
        let wc = 2.0 * std::f64::consts::PI * cutoff.clamp(8.0, sr * 0.49) as f64 / sr as f64;
        // modèle analogique : s = j·tan(w/2)/tan(wc/2)
        let s = (w / 2.0).tan() / (wc / 2.0).tan();
        let mag2 = |num_re: f64, num_im: f64, den_re: f64, den_im: f64| (num_re * num_re + num_im * num_im) / (den_re * den_re + den_im * den_im).max(1e-30);
        let s2 = s * s;
        let lp = |k: f64| mag2(1.0, 0.0, 1.0 - s2, k * s);
        let hp = |k: f64| mag2(-s2, 0.0, 1.0 - s2, k * s);
        let bp = |k: f64| mag2(0.0, k * s, 1.0 - s2, k * s);
        let m = match kind {
            0 => lp(k),
            1 | 9 | 11 | 16 => lp(std::f64::consts::SQRT_2) * lp(k),
            10 => lp(k),
            2 => hp(k),
            3 => hp(std::f64::consts::SQRT_2) * hp(k),
            4 => bp(k),
            5 => bp(std::f64::consts::SQRT_2) * bp(k),
            6 => mag2(1.0 - s2, 0.0, 1.0 - s2, k * s),
            7 => mag2(1.0 + s2, 0.0, 1.0 - s2, k * s),
            _ => 1.0,
        };
        (10.0 * m.max(1e-12).log10()) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtres_stables() {
        for kind in 0..17 {
            let mut f = Filter::new(48000.0);
            let mut acc = 0.0f32;
            for i in 0..48000 {
                let x = if i % 100 < 50 { 0.8 } else { -0.8 };
                let y = f.tick(x, kind, 1000.0 + (i as f32 * 0.01).sin() * 900.0, 0.95, 0.5);
                assert!(y.is_finite(), "type {kind} NaN");
                acc = acc.max(y.abs());
            }
            assert!(acc < 50.0, "type {kind} explose : {acc}");
        }
    }
}
