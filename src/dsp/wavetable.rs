//! Wavetables : frames de 2048 échantillons, mipmaps à bande limitée (FFT),
//! tables intégrées générées par le code, import WAV (chunk `clm` lu si présent).

use rustfft::{num_complex::Complex32, FftPlanner};
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;

pub const FRAME: usize = 2048;
/// Mip-maps par demi-octave : harmoniques max 1023, 724, 512, 362, ..., 2, 1.
pub const LEVELS: usize = 20;
/// Part de la demi-octave (avant chaque changement de niveau) où l'on fond vers le niveau suivant.
const FONDU: f32 = 0.25;
pub const MAX_FRAMES: usize = 256;
/// Au-delà, un repli d'harmonique retombe au-dessus de 20 kHz (inaudible) : on peut
/// donc garder des harmoniques jusqu'à `sr − 20 kHz` au lieu de Nyquist.
const AUDIBLE_HZ: f32 = 20000.0;

/// Longueur maximale d'un niveau de mip (niveaux riches, notes graves).
pub const MAX_LEN: usize = 16384;

/// Longueur du niveau `l` : au moins 16 points par période de sa plus haute harmonique
/// (table suréchantillonnée ×8 : l'interpolation reste propre même au plus grave),
/// entre FRAME et MAX_LEN. Spectre identique, simplement complété de zéros.
#[inline]
pub fn level_len(l: usize) -> usize {
    (16 * max_harm(l)).next_power_of_two().clamp(FRAME, MAX_LEN)
}

/// Nombre d'harmoniques gardées au niveau `l` (1024 · 2^(−l/2), au moins 1).
#[inline]
pub fn max_harm(l: usize) -> usize {
    if l == 0 {
        return FRAME / 2 - 1; // le bin de Nyquist de la table est exclu
    }
    ((1024.0f64 * 2f64.powf(-(l as f64) / 2.0)).floor() as usize).max(1)
}

pub struct Wavetable {
    pub name: String,
    /// frames brutes (pour l'affichage et la sauvegarde)
    pub frames: Vec<Vec<f32>>,
    /// mips[frame][niveau] : level_len(niveau) + GUARD échantillons ; l'échantillon i est à i + 1
    pub mips: Vec<Vec<Vec<f32>>>,
}

/// Gardes autour de chaque frame : 1 avant, 2 après (interpolation 4 points).
pub const GUARD: usize = 3;
/// Niveaux lus en Hermite : ceux de plus de 90 harmoniques (notes sous ~300 Hz), où la table est
/// peu suréchantillonnée et où l'interpolation linéaire crée des images audibles (notes graves).
/// Au-delà, le linéaire est déjà propre et coûte moins.
const HERMITE_MAX_LEVEL: usize = 7;

/// Interpolation 4 points (Hermite / Catmull-Rom) entre `y0` et `y1`.
#[inline]
fn hermite(ym1: f32, y0: f32, y1: f32, y2: f32, t: f32) -> f32 {
    let c1 = 0.5 * (y1 - ym1);
    let c2 = ym1 - 2.5 * y0 + 2.0 * y1 - 0.5 * y2;
    let c3 = 0.5 * (y2 - ym1) + 1.5 * (y0 - y1);
    ((c3 * t + c2) * t + c1) * t + y0
}

impl Wavetable {
    pub fn new(name: impl Into<String>, mut frames: Vec<Vec<f32>>) -> Arc<Wavetable> {
        if frames.is_empty() {
            frames.push(sine_frame());
        }
        frames.truncate(MAX_FRAMES);
        for f in frames.iter_mut() {
            if f.len() != FRAME {
                *f = resample_cycle(f, FRAME);
            }
        }
        let mut planner = FftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(FRAME);
        let invs: Vec<_> = (0..LEVELS).map(|l| planner.plan_fft_inverse(level_len(l))).collect();
        let mut mips = Vec::with_capacity(frames.len());
        let mut buf = vec![Complex32::new(0.0, 0.0); FRAME];
        let mut tmp = vec![Complex32::new(0.0, 0.0); MAX_LEN];
        for f in &frames {
            for (b, &s) in buf.iter_mut().zip(f.iter()) {
                *b = Complex32::new(s, 0.0);
            }
            fwd.process(&mut buf);
            buf[0] = Complex32::new(0.0, 0.0); // retire le DC
            let mut levels = Vec::with_capacity(LEVELS);
            for l in 0..LEVELS {
                let max_h = max_harm(l);
                let len = level_len(l);
                let t = &mut tmp[..len];
                t.iter_mut().for_each(|c| *c = Complex32::new(0.0, 0.0));
                for h in 1..=max_h.min(FRAME / 2 - 1) {
                    t[h] = buf[h];
                    t[len - h] = buf[FRAME - h];
                }
                invs[l].process(t);
                // [x[N−1], x[0..N], x[0], x[1]] : gardes pour l'interpolation 4 points
                let mut out = Vec::with_capacity(len + GUARD);
                out.push(t[len - 1].re / FRAME as f32);
                for c in t.iter() {
                    out.push(c.re / FRAME as f32);
                }
                out.push(out[1]);
                out.push(out[2]);
                levels.push(out);
            }
            mips.push(levels);
        }
        // Normalise la table entière sur le niveau le plus riche
        let mut peak = 0.0f32;
        // (sur la grille de FRAME points : même gain qu avec des niveaux de 2048 points)
        let step = level_len(0) / FRAME;
        for m in &mips {
            for s in m[0][1..1 + level_len(0)].iter().step_by(step) {
                peak = peak.max(s.abs());
            }
        }
        if peak > 1e-6 {
            let g = 1.0 / peak;
            for m in mips.iter_mut() {
                for l in m.iter_mut() {
                    for s in l.iter_mut() {
                        *s *= g;
                    }
                }
            }
        }
        Arc::new(Wavetable { name: name.into(), frames, mips })
    }

    pub fn num_frames(&self) -> usize {
        self.mips.len()
    }

    /// Niveau de mipmap pour un incrément de phase (cycles/échantillon) à `sr` Hz.
    /// Renvoie `(l, w)` : lire `w · niveau l + (1 − w) · niveau l+1`. Le niveau `l` est
    /// le plus riche sans repli audible ; le fondu vers `l+1` rend la brillance continue
    /// quand la hauteur varie (glide, vibrato) au lieu de sauter d'un niveau à l'autre.
    /// `marge` : autorise les harmoniques jusqu'à `sr − 20 kHz` (repli inaudible). À réserver
    /// à une lecture sans warp : un warp étale le spectre et la marge ne tient plus.
    #[inline]
    pub fn level_for(inc: f32, sr: f32, marge: bool) -> (usize, f32) {
        let inc = inc.abs().max(1e-9);
        let limit = if marge { (1.0 - AUDIBLE_HZ / sr.max(1.0)).max(0.5) } else { 0.5 }; // cycles/échantillon
        let allowed = limit / inc; // harmoniques autorisées
        let x = 2.0 * (1024.0 / allowed).log2(); // niveau continu (demi-octaves)
        let l = x.ceil().max(0.0);
        if l >= (LEVELS - 1) as f32 {
            return (LEVELS - 1, 1.0);
        }
        // l − x ∈ [0, 1) : distance au prochain changement de niveau ; fondu sur la fin seulement
        (l as usize, ((l - x) / FONDU).min(1.0))
    }

    /// Lecture : phase 0..1, position 0..1, interpolation linéaire entre frames si `smooth`.
    /// Dans une frame : Hermite sur les niveaux riches, linéaire sinon.
    #[inline]
    pub fn read(&self, phase: f32, pos: f32, level: usize, smooth: bool) -> f32 {
        self.read_mix(phase, pos, level, 1.0, smooth)
    }

    /// Lecture avec fondu entre les niveaux `level` (poids `w`) et `level + 1`.
    #[inline]
    pub fn read_mix(&self, phase: f32, pos: f32, level: usize, w: f32, smooth: bool) -> f32 {
        let n = self.mips.len();
        let fp = pos.clamp(0.0, 1.0) * (n - 1) as f32;
        let two = w < 0.999 && level + 1 < LEVELS;
        let one = |t: &[f32], l: usize| {
            let len = t.len() - GUARD;
            let x = phase * len as f32;
            let j = (x as usize & (len - 1)) + 1; // +1 : garde avant la frame
            let fr = x - x.floor();
            if l <= HERMITE_MAX_LEVEL {
                hermite(t[j - 1], t[j], t[j + 1], t[j + 2], fr)
            } else {
                t[j] + (t[j + 1] - t[j]) * fr
            }
        };
        let at = |m: &Vec<Vec<f32>>| {
            let a = one(&m[level], level);
            if two { a + (one(&m[level + 1], level + 1) - a) * (1.0 - w) } else { a }
        };
        if smooth && n > 1 {
            let f0 = fp.floor() as usize;
            let f1 = (f0 + 1).min(n - 1);
            let t = fp - f0 as f32;
            let va = at(&self.mips[f0]);
            let vb = at(&self.mips[f1]);
            va + (vb - va) * t
        } else {
            at(&self.mips[(fp.round() as usize).min(n - 1)])
        }
    }

    /// Frame interpolée pour l'affichage.
    pub fn display_frame(&self, pos: f32, out: &mut Vec<f32>, points: usize) {
        out.clear();
        for k in 0..points {
            out.push(self.read(k as f32 / points as f32, pos, 0, true));
        }
    }
}

pub fn sine_frame() -> Vec<f32> {
    (0..FRAME).map(|i| (2.0 * PI * i as f32 / FRAME as f32).sin()).collect()
}

fn resample_cycle(src: &[f32], n: usize) -> Vec<f32> {
    if src.is_empty() {
        return sine_frame();
    }
    let m = src.len();
    (0..n)
        .map(|i| {
            let x = i as f32 * m as f32 / n as f32;
            let i0 = x as usize % m;
            let i1 = (i0 + 1) % m;
            let t = x - x.floor();
            src[i0] + (src[i1] - src[i0]) * t
        })
        .collect()
}

fn additive(f: impl Fn(usize) -> f32, max_h: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; FRAME];
    for h in 1..=max_h {
        let a = f(h);
        if a.abs() < 1e-7 {
            continue;
        }
        for (i, s) in out.iter_mut().enumerate() {
            *s += a * (2.0 * PI * h as f32 * i as f32 / FRAME as f32).sin();
        }
    }
    out
}

fn morph(a: &[f32], b: &[f32], t: f32) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + (y - x) * t).collect()
}

pub const BUILTIN_TABLES: &[&str] = &["Basic Shapes", "Sine", "PWM", "Harmonic Sweep", "Sync Sweep", "Formant", "FM", "Digital", "Saw Stack", "Pluck Fold"];

pub fn builtin(name: &str) -> Arc<Wavetable> {
    let frames: Vec<Vec<f32>> = match name {
        "Sine" => vec![sine_frame()],
        "Basic Shapes" => {
            // sinus → triangle → scie → carré, 4 frames (interpolation lissée entre elles)
            let sine = sine_frame();
            let tri: Vec<f32> = (0..FRAME).map(|i| { let p = i as f32 / FRAME as f32; if p < 0.25 { 4.0 * p } else if p < 0.75 { 2.0 - 4.0 * p } else { 4.0 * p - 4.0 } }).collect();
            let saw: Vec<f32> = (0..FRAME).map(|i| { let p = i as f32 / FRAME as f32; if p < 0.5 { 2.0 * p } else { 2.0 * p - 2.0 } }).collect();
            let sq: Vec<f32> = (0..FRAME).map(|i| if i < FRAME / 2 { 1.0 } else { -1.0 }).collect();
            vec![sine, tri, saw, sq]
        }
        "PWM" => (0..64)
            .map(|k| {
                let w = 0.5 - 0.47 * k as f32 / 63.0;
                (0..FRAME).map(|i| if (i as f32 / FRAME as f32) < w { 1.0 } else { -1.0 }).collect()
            })
            .collect(),
        "Harmonic Sweep" => (0..64)
            .map(|k| {
                let n = 1 + k * 2;
                additive(|h| if h <= n { 1.0 / (h as f32).sqrt() } else { 0.0 }, 160)
            })
            .collect(),
        "Sync Sweep" => (0..64)
            .map(|k| {
                let ratio = 1.0 + 7.0 * k as f32 / 63.0;
                (0..FRAME).map(|i| { let p = (i as f32 / FRAME as f32 * ratio).fract(); (2.0 * p - 1.0) * (1.0 - i as f32 / FRAME as f32 * 0.3) }).collect()
            })
            .collect(),
        "Formant" => {
            // Voyelles A-E-I-O-U : enveloppe de formants sur une scie
            let vowels: [[f32; 3]; 5] = [[800.0, 1150.0, 2900.0], [400.0, 1600.0, 2700.0], [270.0, 2300.0, 3000.0], [450.0, 800.0, 2830.0], [325.0, 700.0, 2530.0]];
            let base = 110.0;
            let mut out = Vec::new();
            for k in 0..64 {
                let t = k as f32 / 63.0 * 4.0;
                let a = t.floor() as usize;
                let b = (a + 1).min(4);
                let fr = t - a as f32;
                let f: Vec<f32> = (0..3).map(|j| vowels[a][j] + (vowels[b][j] - vowels[a][j]) * fr).collect();
                out.push(additive(
                    |h| {
                        let hz = h as f32 * base;
                        let mut g = 0.0;
                        for (j, &fc) in f.iter().enumerate() {
                            let bw = 80.0 + 40.0 * j as f32;
                            g += (1.0 / (j as f32 + 1.0)) / (1.0 + ((hz - fc) / bw).powi(2));
                        }
                        g / h as f32
                    },
                    160,
                ));
            }
            out
        }
        "FM" => (0..64)
            .map(|k| {
                let idx = 6.0 * k as f32 / 63.0;
                (0..FRAME).map(|i| { let p = 2.0 * PI * i as f32 / FRAME as f32; (p + idx * (2.0 * p).sin()).sin() }).collect()
            })
            .collect(),
        "Digital" => (0..32)
            .map(|k| {
                let steps = (2 + k * 2) as f32;
                (0..FRAME).map(|i| { let p = i as f32 / FRAME as f32; let s = (2.0 * PI * p).sin() + 0.5 * (6.0 * PI * p).sin(); (s * steps).round() / steps }).collect()
            })
            .collect(),
        "Saw Stack" => (0..32)
            .map(|k| {
                let d = 1.0 + k as f32 * 0.02;
                (0..FRAME).map(|i| { let p = i as f32 / FRAME as f32; let a = 2.0 * p.fract() - 1.0; let b = 2.0 * (p * 2.0 * d).fract() - 1.0; a + 0.5 * b }).collect()
            })
            .collect(),
        "Pluck Fold" => (0..64)
            .map(|k| {
                let g = 1.0 + 6.0 * k as f32 / 63.0;
                (0..FRAME).map(|i| { let s = (2.0 * PI * i as f32 / FRAME as f32).sin() * g; (s * PI * 0.5).sin() }).collect()
            })
            .collect(),
        _ => vec![sine_frame()],
    };
    Wavetable::new(name, frames)
}

/// Lit le chunk `clm` (format des wavetables Serum : "<!>2048 ...") pour la taille de frame.
fn clm_frame_size(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let sz = u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]) as usize;
        if id == b"clm " && i + 8 + sz <= bytes.len() {
            let txt = String::from_utf8_lossy(&bytes[i + 8..i + 8 + sz]);
            let digits: String = txt.trim_start_matches("<!>").chars().take_while(|c| c.is_ascii_digit()).collect();
            return digits.parse().ok().filter(|&n: &usize| n >= 16 && n <= 65536);
        }
        i += 8 + sz + (sz & 1);
    }
    None
}

/// Lit un WAV en mono f32 + fréquence d'échantillonnage.
pub fn read_wav_mono(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let (ch, sr) = read_wav(path)?;
    if ch.len() == 1 {
        return Ok((ch.into_iter().next().unwrap(), sr));
    }
    let n = ch[0].len();
    let mut out = vec![0.0; n];
    for c in &ch {
        for (o, s) in out.iter_mut().zip(c) {
            *o += s / ch.len() as f32;
        }
    }
    Ok((out, sr))
}

/// Lit un WAV en canaux séparés f32.
pub fn read_wav(path: &Path) -> Result<(Vec<Vec<f32>>, u32), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = r.spec();
    let chs = spec.channels.max(1) as usize;
    let inter: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().map(|s| s.unwrap_or(0.0)).collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.unwrap_or(0) as f32 * scale).collect()
        }
    };
    let mut out = vec![Vec::with_capacity(inter.len() / chs); chs];
    for (i, s) in inter.into_iter().enumerate() {
        out[i % chs].push(s);
    }
    Ok((out, spec.sample_rate))
}

/// Importe un WAV comme wavetable.
pub fn load_wavetable(path: &Path) -> Result<Arc<Wavetable>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let frame = clm_frame_size(&bytes).unwrap_or(FRAME);
    let (mono, _) = read_wav_mono(path)?;
    if mono.is_empty() {
        return Err("fichier vide".into());
    }
    let frames: Vec<Vec<f32>> = if mono.len() < frame {
        vec![mono] // cycle unique plus court : rééchantillonné
    } else {
        mono.chunks(frame).filter(|c| c.len() == frame).map(|c| c.to_vec()).collect()
    };
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    Ok(Wavetable::new(name, frames))
}

/// Écrit une wavetable au format WAV float 32 avec chunk clm (compatible import).
pub fn save_wavetable(t: &Wavetable, path: &Path) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: 44100, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for f in &t.frames {
        for &s in f {
            w.write_sample(s).map_err(|e| e.to_string())?;
        }
    }
    w.finalize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mip_levels() {
        assert_eq!(Wavetable::level_for(1.0 / 2048.0, 48000.0, true), (0, 1.0));
        assert_eq!(Wavetable::level_for(0.4, 48000.0, true).0, LEVELS - 1);
        for sr in [44100.0f32, 48000.0, 96000.0] {
            let limit = (1.0 - 20000.0 / sr).max(0.5);
            let mut prev = None;
            for c in 0..2000 {
                // balayage fin de 20 Hz à 20 kHz
                let hz = 20.0 * 1000f32.powf(c as f32 / 1999.0);
                let inc = hz / sr;
                let (l, w) = Wavetable::level_for(inc, sr, true);
                // le niveau principal ne replie jamais dans l'audible
                assert!(max_harm(l) as f32 * inc <= limit + 1e-6, "{sr} {hz} niveau {l}");
                assert!((0.0..=1.0).contains(&w));
                // continuité : niveau effectif (l + 1 − w) croissant, sans saut > 0,05
                let eff = l as f32 + 1.0 - w;
                if let Some(p) = prev {
                    assert!(eff >= p - 1e-4 && eff - p < 0.05, "{sr} {hz} : {p} -> {eff}");
                }
                prev = Some(eff);
            }
        }
    }
    #[test]
    fn lecture_hermite_precise_et_continue() {
        // sinus au niveau 0 (Hermite) : erreur limitée par la phase f32 (~5e-7) ; le linéaire donne 1,18e-6
        let t = builtin("Sine");
        let mut e = 0.0f32;
        for k in 0..20000 {
            let ph = k as f32 / 20000.0;
            let v = t.read(ph, 0.0, 0, false);
            e = e.max((v - (2.0 * PI * ph).sin()).abs());
        }
        assert!(e < 8e-7, "erreur {e}");
        // jointure de la frame : pas de saut entre la fin et le début
        for l in [0, 2, 5, LEVELS - 1] {
            let a = t.read(1.0 - 1e-6, 0.0, l, false);
            let b = t.read(0.0, 0.0, l, false);
            assert!((a - b).abs() < 1e-3, "niveau {l} : {a} / {b}");
        }
    }
    #[test]
    fn niveaux_demi_octave() {
        assert_eq!(max_harm(0), 1023);
        assert_eq!(max_harm(2), 512);
        assert_eq!(max_harm(LEVELS - 1), 1);
        for l in 1..LEVELS {
            // décroissant (palier possible tout en bas, l'arrondi par défaut évite le repli)
            assert!(max_harm(l) <= max_harm(l - 1));
            if l < 17 {
                assert!(max_harm(l) < max_harm(l - 1));
            }
        }
    }
    #[test]
    fn aucun_niveau_muet() {
        // le dernier niveau garde la fondamentale (avant : vide → oscillateur muet)
        let t = builtin("Basic Shapes");
        for f in 0..t.num_frames() {
            for l in 0..LEVELS {
                let pk = t.mips[f][l].iter().fold(0.0f32, |a, b| a.max(b.abs()));
                assert!(pk > 0.1, "frame {f} niveau {l} muet ({pk})");
            }
        }
    }
    #[test]
    fn builtins_ok() {
        for n in BUILTIN_TABLES {
            let t = builtin(n);
            assert!(t.num_frames() >= 1);
            let v = t.read(0.3, 0.5, 3, true);
            assert!(v.is_finite());
        }
    }

    /// Construction et mémoire d une table de 256 frames :
    /// `cargo test --release cout_table_256 -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn cout_table_256() {
        let frames: Vec<Vec<f32>> = (0..256).map(|k| (0..FRAME).map(|i| ((i * (k + 1)) as f32 * 0.001).sin()).collect()).collect();
        let t = std::time::Instant::now();
        let w = Wavetable::new("t", frames);
        let el = t.elapsed().as_secs_f64();
        let pts: usize = w.mips.iter().map(|f| f.iter().map(|l| l.len()).sum::<usize>()).sum();
        println!("table 256 frames : {el:.2} s, {:.0} Mo", pts as f64 * 4.0 / 1e6);
    }
}
