//! Piste « sample mélodique » : un son de la bibliothèque joué sur tout le clavier.
//! La hauteur se fait par rééchantillonnage (la vitesse suit, comme un sampler classique).

use super::engine::StereoSample;
use super::model::SamplerSettings;

pub const SAMPLER_VOICES: usize = 16;

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    key: u8,
    pos: f64,
    rate: f64,
    target: f64,
    /// la boucle a déjà été parcourue (repli du noyau avant le début de boucle)
    wrapped: bool,
    vel: f32,
    env: f32,
    /// 0 attaque, 1 déclin/maintien, 2 relâchement
    stage: u8,
}

pub struct SamplerState {
    voices: [Voice; SAMPLER_VOICES],
    /// vitesse de la dernière note (point de départ du glide)
    last_rate: f64,
}

impl Default for SamplerState {
    fn default() -> Self {
        SamplerState { voices: [Voice::default(); SAMPLER_VOICES], last_rate: 0.0 }
    }
}

/// Bornes en échantillons : (début, fin, début de boucle).
fn bounds(s: &SamplerSettings, len: usize) -> (f64, f64, f64) {
    let n = len.saturating_sub(3) as f64;
    let a = (s.start.clamp(0.0, 1.0) as f64 * n).floor();
    let b = (s.end.clamp(0.0, 1.0) as f64 * n).max(a + 1.0).min(n);
    let ls = (s.loop_start.clamp(0.0, 1.0) as f64 * n).clamp(a, (b - 1.0).max(a));
    (a, b, ls)
}

impl SamplerState {
    pub fn reset(&mut self) {
        self.voices = [Voice::default(); SAMPLER_VOICES];
        self.last_rate = 0.0;
    }

    fn rate_for(s: &SamplerSettings, smp: &StereoSample, sr: f32, key: u8) -> f64 {
        let semis = key as f64 - s.root as f64 + s.tune as f64;
        smp.sr as f64 / sr as f64 * 2f64.powf(semis / 12.0)
    }

    pub fn note_on(&mut self, s: &SamplerSettings, smp: &StereoSample, sr: f32, key: u8, vel: f32) {
        if smp.l.len() < 4 {
            return;
        }
        let rate = Self::rate_for(s, smp, sr, key);
        let glide = s.glide > 0.0 && self.last_rate > 0.0;
        // mono : la note tenue change de hauteur sans repartir (legato)
        if s.mono {
            if let Some(v) = self.voices.iter_mut().find(|v| v.active && v.stage < 2) {
                v.key = key;
                v.vel = vel;
                v.target = rate;
                if !glide {
                    v.rate = rate;
                }
                self.last_rate = rate;
                return;
            }
            for v in self.voices.iter_mut() {
                v.active = false;
            }
        }
        let (a, _, _) = bounds(s, smp.l.len());
        let vi = self.voices.iter().position(|v| !v.active).unwrap_or_else(|| {
            (0..SAMPLER_VOICES).min_by(|&x, &y| self.voices[x].env.partial_cmp(&self.voices[y].env).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0)
        });
        self.voices[vi] = Voice { active: true, key, pos: a, rate: if glide { self.last_rate } else { rate }, target: rate, wrapped: false, vel, env: 0.0, stage: 0 };
        self.last_rate = rate;
    }

    pub fn note_off(&mut self, key: u8) {
        for v in self.voices.iter_mut() {
            if v.active && v.key == key && v.stage < 2 {
                v.stage = 2;
            }
        }
    }

    pub fn release_all(&mut self) {
        for v in self.voices.iter_mut() {
            if v.active {
                v.stage = 2;
            }
        }
    }

    /// Écrit (remplace) le rendu dans `l`/`r`. `taps` : points du noyau sinc (16 live, 64 export).
    pub fn process(&mut self, s: &SamplerSettings, smp: Option<&StereoSample>, sr: f32, taps: usize, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let Some(smp) = smp else { return };
        let len = smp.l.len().min(smp.r.len());
        if len < 4 {
            return;
        }
        let (_, b, ls) = bounds(s, len);
        let looped = s.looped && b - ls >= 16.0;
        let att = 1.0 / (s.attack.max(0.001) * sr);
        let kd = (-1.0 / (s.decay.max(0.001) * sr * 0.25)).exp();
        let kr = (-1.0 / (s.release.max(0.002) * sr * 0.25)).exp();
        let kg = if s.glide > 0.0 { 1.0 - (-1.0 / (s.glide as f64 * sr as f64 * 0.25)).exp() } else { 1.0 };
        let sus = s.sustain.clamp(0.0, 1.0);
        let gain = s.level;
        // 2 ms de fondu avant la fin d'un son non bouclé : pas de clic si la fin est coupée
        let fade = 0.002 * smp.sr as f64;
        let kern = crate::dsp::resample::kernel(taps);
        let nlv = smp.levels();
        for v in self.voices.iter_mut() {
            if !v.active {
                continue;
            }
            for k in 0..l.len() {
                match v.stage {
                    0 => {
                        v.env += att;
                        if v.env >= 1.0 {
                            v.env = 1.0;
                            v.stage = 1;
                        }
                    }
                    1 => v.env = sus + (v.env - sus) * kd,
                    _ => {
                        v.env *= kr;
                        if v.env < 1e-4 {
                            v.active = false;
                            break;
                        }
                    }
                }
                if v.pos >= b {
                    if looped {
                        v.pos = ls + (v.pos - b) % (b - ls);
                        v.wrapped = true;
                    } else {
                        v.active = false;
                        break;
                    }
                }
                let mut g = v.env * v.vel * gain;
                if !looped {
                    g *= ((b - v.pos) / fade).min(1.0) as f32;
                }
                let (lv, sc, inv) = crate::dsp::resample::pick(v.rate, nlv);
                let (cl, cr) = smp.level(lv);
                let edge = if looped {
                    crate::dsp::resample::Edge::Loop { ls, le: b, below: v.wrapped, above: true }
                } else {
                    crate::dsp::resample::Edge::Zero
                };
                let [yl, yr] = crate::dsp::resample::read(kern, [cl, cr], v.pos * inv, sc, edge.scaled(inv));
                l[k] += yl * g;
                r[k] += yr * g;
                v.rate += (v.target - v.rate) * kg;
                v.pos += v.rate;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(f: f32, sr: f32, n: usize) -> StereoSample {
        let l: Vec<f32> = (0..n).map(|i| (i as f32 * f * std::f32::consts::TAU / sr).sin() * 0.5).collect();
        StereoSample::new("s".into(), l.clone(), l, sr)
    }
    fn crossings(x: &[f32]) -> usize {
        x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count()
    }
    fn play(s: &SamplerSettings, smp: &StereoSample, key: u8, n: usize) -> Vec<f32> {
        let mut st = SamplerState::default();
        st.note_on(s, smp, 48000.0, key, 1.0);
        let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
        st.process(s, Some(smp), 48000.0, 16, &mut l, &mut r);
        l
    }

    #[test]
    fn hauteur_suit_la_note() {
        let smp = sine(220.0, 48000.0, 96000);
        let s = SamplerSettings::default();
        let a = crossings(&play(&s, &smp, 60, 24000));
        let b = crossings(&play(&s, &smp, 72, 24000));
        let c = crossings(&play(&s, &smp, 67, 24000));
        assert!((a as i32 - 110).abs() <= 2, "{a}");
        assert!((b as i32 - 220).abs() <= 2, "octave : {b}");
        assert!((c as f32 / a as f32 - 1.4983).abs() < 0.03, "quinte : {c}/{a}");
    }

    #[test]
    fn relache_et_boucle() {
        let smp = sine(220.0, 48000.0, 4800);
        // sans boucle : le son s'arrête à la fin (0,1 s)
        let s = SamplerSettings::default();
        let out = play(&s, &smp, 60, 9600);
        assert!(out[6000..].iter().all(|x| x.abs() < 1e-6));
        // bouclé : il continue tant que la note est tenue, puis s'éteint au relâchement
        let s = SamplerSettings { looped: true, loop_start: 0.5, release: 0.01, ..SamplerSettings::default() };
        let mut st = SamplerState::default();
        st.note_on(&s, &smp, 48000.0, 60, 1.0);
        let (mut l, mut r) = (vec![0.0; 9600], vec![0.0; 9600]);
        st.process(&s, Some(&smp), 48000.0, 16, &mut l, &mut r);
        assert!(l[8000..].iter().any(|x| x.abs() > 0.1));
        st.note_off(60);
        st.process(&s, Some(&smp), 48000.0, 16, &mut l, &mut r);
        assert!(l[6000..].iter().all(|x| x.abs() < 1e-3));
    }

    #[test]
    fn glide_continu_aux_passages_d_octave() {
        // sinus 375 Hz (période 128, boucle exacte), glide de −12 à +36 : la vitesse franchit
        // 2 et 4 (changement de niveau de mips). Amplitude constante à ±0,1 dB, aucun saut.
        let mut l: Vec<f32> = (0..128 * 200).map(|i| (i as f32 * std::f32::consts::TAU / 128.0).sin() * 0.5).collect();
        l.extend_from_slice(&[0.0; 3]);
        let smp = StereoSample::new("s".into(), l.clone(), l, 48000.0);
        let s = SamplerSettings { looped: true, loop_start: 0.0, mono: true, glide: 0.4, attack: 0.001, ..SamplerSettings::default() };
        for taps in [16, 64] {
            let mut st = SamplerState::default();
            let n = 96000;
            let (mut a, mut b) = (vec![0.0; n], vec![0.0; n]);
            st.note_on(&s, &smp, 48000.0, 48, 1.0);
            st.process(&s, Some(&smp), 48000.0, taps, &mut a[..4800], &mut b[..4800]);
            st.note_on(&s, &smp, 48000.0, 96, 1.0);
            st.process(&s, Some(&smp), 48000.0, taps, &mut a[4800..], &mut b[4800..]);
            let tol = 10f32.powf(0.1 / 20.0);
            for (w, c) in a[2400..].chunks(512).enumerate() {
                let pk = c.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                // crête échantillonnée : jusqu'à −0,17 dB sous la vraie à 3 kHz (16 points par période)
                assert!(pk < 0.5 * tol && pk > 0.5 * 0.975, "{taps} points, fenêtre {w} : crête {pk}");
            }
            let pente = 0.5 * std::f32::consts::TAU * 3000.0 / 48000.0 * 1.05;
            for k in 2400..n - 1 {
                assert!((a[k + 1] - a[k]).abs() < pente, "{taps} points : saut en {k}");
            }
        }
    }
}
