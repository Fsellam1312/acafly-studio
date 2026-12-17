//! Enveloppes DAHDSR à courbes et LFO (formes, sync tempo, chaos, dessin).

use std::f32::consts::PI;

/// Courbe : c > 0 → départ rapide (convexe), c < 0 → départ lent.
#[inline]
pub fn shape(x: f32, c: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if c >= 0.0 {
        1.0 - (1.0 - x).powf(1.0 + c * 5.0)
    } else {
        x.powf(1.0 - c * 5.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    Idle,
    Delay,
    Attack,
    Hold,
    Decay,
    Sustain,
    Release,
}

#[derive(Clone, Copy, Default)]
pub struct EnvParams {
    pub delay: f32,
    pub attack: f32,
    pub hold: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    pub ac: f32,
    pub dc: f32,
    pub rc: f32,
}

#[derive(Clone, Copy)]
pub struct Env {
    pub stage: Stage,
    t: f32,
    pub level: f32,
    from: f32,
}

impl Default for Env {
    fn default() -> Self {
        Env { stage: Stage::Idle, t: 0.0, level: 0.0, from: 0.0 }
    }
}

impl Env {
    pub fn trigger(&mut self, retrig_from_current: bool) {
        self.from = if retrig_from_current { self.level } else { 0.0 };
        if !retrig_from_current {
            self.level = 0.0;
        }
        self.stage = Stage::Delay;
        self.t = 0.0;
    }
    pub fn release(&mut self) {
        if self.stage != Stage::Idle && self.stage != Stage::Release {
            self.from = self.level;
            self.stage = Stage::Release;
            self.t = 0.0;
        }
    }
    pub fn is_idle(&self) -> bool {
        self.stage == Stage::Idle
    }

    #[inline]
    pub fn tick(&mut self, p: &EnvParams, dt: f32) -> f32 {
        loop {
            match self.stage {
                Stage::Idle => {
                    self.level = 0.0;
                    return 0.0;
                }
                Stage::Delay => {
                    if self.t >= p.delay {
                        self.stage = Stage::Attack;
                        self.t = 0.0;
                        continue;
                    }
                    self.level = self.from;
                }
                Stage::Attack => {
                    if self.t >= p.attack {
                        self.stage = Stage::Hold;
                        self.t = 0.0;
                        self.level = 1.0;
                        continue;
                    }
                    let x = self.t / p.attack.max(1e-6);
                    self.level = self.from + (1.0 - self.from) * shape(x, p.ac);
                }
                Stage::Hold => {
                    if self.t >= p.hold {
                        self.stage = Stage::Decay;
                        self.t = 0.0;
                        continue;
                    }
                    self.level = 1.0;
                }
                Stage::Decay => {
                    if self.t >= p.decay {
                        self.stage = Stage::Sustain;
                        self.t = 0.0;
                        continue;
                    }
                    let x = self.t / p.decay.max(1e-6);
                    self.level = p.sustain + (1.0 - p.sustain) * (1.0 - shape(x, -p.dc));
                }
                Stage::Sustain => {
                    self.level = p.sustain;
                }
                Stage::Release => {
                    if self.t >= p.release {
                        self.stage = Stage::Idle;
                        self.level = 0.0;
                        return 0.0;
                    }
                    let x = self.t / p.release.max(1e-6);
                    self.level = self.from * (1.0 - shape(x, -p.rc));
                }
            }
            self.t += dt;
            return self.level;
        }
    }
}

// ---------- LFO ----------

pub struct LfoParams<'a> {
    pub hz: f32,
    pub shape: usize,
    pub mode: usize, // 0 trig, 1 free, 2 env
    pub phase: f32,
    pub smooth: f32,
    pub rise: f32,
    pub delay: f32,
    pub draw: &'a [f32],
}

#[derive(Clone, Copy)]
pub struct Lfo {
    pub phase: f32,
    elapsed: f32,
    sh: f32,
    sh_prev: f32,
    chaos: [f32; 3],
    out: f32,
    done: bool,
    rng: u32,
}

impl Lfo {
    pub fn new(seed: u32) -> Self {
        Lfo { phase: 0.0, elapsed: 0.0, sh: 0.5, sh_prev: 0.5, chaos: [0.1, 0.0, 0.0], out: 0.0, done: false, rng: seed | 1 }
    }
    #[inline]
    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng as f32) / (u32::MAX as f32)
    }
    pub fn trigger(&mut self, start_phase: f32) {
        self.phase = start_phase.fract();
        self.elapsed = 0.0;
        self.done = false;
        self.chaos = [0.1, 0.0, 0.0];
        let r = self.rand();
        self.sh_prev = self.sh;
        self.sh = r;
    }

    /// Avance de `dt` secondes ; renvoie la valeur 0..1.
    pub fn tick(&mut self, p: &LfoParams, dt: f32) -> f32 {
        self.elapsed += dt;
        let active = self.elapsed >= p.delay;
        let mut wrapped = false;
        if active && !self.done {
            self.phase += p.hz * dt;
            if self.phase >= 1.0 {
                if p.mode == 2 {
                    self.phase = 1.0;
                    self.done = true;
                } else {
                    self.phase = self.phase.fract();
                    wrapped = true;
                }
            }
        }
        if wrapped {
            self.sh_prev = self.sh;
            self.sh = self.rand();
        }
        let ph = if p.mode == 2 { self.phase.min(0.99999) } else { (self.phase + p.phase).fract() };
        let raw = match p.shape {
            0 => 0.5 + 0.5 * (2.0 * PI * ph).sin(),
            1 => if ph < 0.5 { 2.0 * ph } else { 2.0 - 2.0 * ph },
            2 => ph,
            3 => 1.0 - ph,
            4 => if ph < 0.5 { 1.0 } else { 0.0 },
            5 => self.sh,
            6 => {
                let t = 0.5 - 0.5 * (PI * self.phase).cos();
                self.sh_prev + (self.sh - self.sh_prev) * t
            }
            7 | 8 => {
                // Attracteurs, intégrés à une vitesse proportionnelle à la fréquence
                let steps = 4;
                let h = (p.hz * dt * 2.0 / steps as f32).min(0.02);
                for _ in 0..steps {
                    let [x, y, z] = self.chaos;
                    if p.shape == 7 {
                        self.chaos = [x + h * 10.0 * (y - x), y + h * (x * (28.0 - z) - y), z + h * (x * y - 8.0 / 3.0 * z)];
                    } else {
                        self.chaos = [x + h * (-y - z) * 6.0, y + h * (x + 0.2 * y) * 6.0, z + h * (0.2 + z * (x - 5.7)) * 6.0];
                    }
                }
                if !self.chaos.iter().all(|v| v.is_finite()) {
                    self.chaos = [0.1, 0.0, 0.0];
                }
                let s = if p.shape == 7 { 20.0 } else { 12.0 };
                (0.5 + self.chaos[0] / (2.0 * s)).clamp(0.0, 1.0)
            }
            9 => {
                let n = p.draw.len().max(1);
                let x = ph * n as f32;
                let i0 = x as usize % n;
                let i1 = (i0 + 1) % n;
                let t = x - x.floor();
                let a = p.draw.get(i0).copied().unwrap_or(0.0);
                let b = p.draw.get(i1).copied().unwrap_or(0.0);
                a + (b - a) * t
            }
            _ => 0.0,
        };
        let raw = if active { raw } else { 0.0 };
        let rise = if p.rise > 0.0 { ((self.elapsed - p.delay) / p.rise).clamp(0.0, 1.0) } else { 1.0 };
        let target = raw * rise;
        if p.smooth > 0.001 {
            let tau = p.smooth * p.smooth * 0.2;
            let a = 1.0 - (-dt / tau).exp();
            self.out += (target - self.out) * a;
        } else {
            self.out = target;
        }
        self.out
    }
}

/// Valeur d'affichage d'une forme de LFO (sans état aléatoire).
pub fn lfo_preview(shape_ix: usize, ph: f32, draw: &[f32]) -> f32 {
    match shape_ix {
        0 => 0.5 + 0.5 * (2.0 * PI * ph).sin(),
        1 => if ph < 0.5 { 2.0 * ph } else { 2.0 - 2.0 * ph },
        2 => ph,
        3 => 1.0 - ph,
        4 => if ph < 0.5 { 1.0 } else { 0.0 },
        5 => [0.2, 0.8, 0.5, 0.9, 0.1, 0.6, 0.3, 0.7][(ph * 8.0) as usize % 8],
        6 => 0.5 + 0.3 * (2.0 * PI * ph * 2.0).sin() + 0.15 * (2.0 * PI * ph * 5.0).cos(),
        7 | 8 => 0.5 + 0.35 * (ph * 17.0).sin() * (ph * 5.3).cos(),
        9 => {
            let n = draw.len().max(1);
            let x = ph * n as f32;
            let i0 = x as usize % n;
            let i1 = (i0 + 1) % n;
            let t = x - x.floor();
            draw[i0] + (draw[i1] - draw[i0]) * t
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn env_cycle() {
        let p = EnvParams { delay: 0.0, attack: 0.01, hold: 0.0, decay: 0.1, sustain: 0.5, release: 0.1, ac: 0.0, dc: -0.5, rc: -0.5 };
        let mut e = Env::default();
        e.trigger(false);
        let dt = 1.0 / 48000.0;
        let mut peak: f32 = 0.0;
        for _ in 0..24000 {
            peak = peak.max(e.tick(&p, dt));
        }
        assert!((peak - 1.0).abs() < 0.01);
        assert!((e.level - 0.5).abs() < 0.01);
        e.release();
        for _ in 0..6000 {
            e.tick(&p, dt);
        }
        assert!(e.is_idle());
    }
}
