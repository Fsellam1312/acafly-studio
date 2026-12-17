//! Écriture WAV PCM non compressé (16 bits avec dither mis en forme, 24 bits avec dither TPDF,
//! 32 bits float)
//! et vérification de l'en-tête après écriture.

use crate::dsp::master::Dither;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    I16,
    I24,
    F32,
}
impl Depth {
    pub fn label(&self) -> &'static str {
        match self {
            Depth::I16 => "16 bits (dither mis en forme)",
            Depth::I24 => "24 bits (dither TPDF)",
            Depth::F32 => "32 bits float",
        }
    }
    pub fn bits(&self) -> u16 {
        match self {
            Depth::I16 => 16,
            Depth::I24 => 24,
            Depth::F32 => 32,
        }
    }
}

pub fn write(path: &Path, l: &[f32], r: &[f32], sr: u32, depth: Depth) -> Result<(), String> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: sr,
        bits_per_sample: depth.bits(),
        sample_format: if depth == Depth::F32 { hound::SampleFormat::Float } else { hound::SampleFormat::Int },
    };
    let tmp = path.with_extension("wav.tmp~");
    {
        let mut w = hound::WavWriter::create(&tmp, spec).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let n = l.len().min(r.len());
        let mut dith = match depth {
            Depth::I16 => Some(Dither::new(16, sr, true)),
            Depth::I24 => Some(Dither::new(24, sr, false)),
            Depth::F32 => None,
        };
        for i in 0..n {
            for (c, &x) in [l[i], r[i]].iter().enumerate() {
                match (depth, dith.as_mut()) {
                    (Depth::I16, Some(d)) => w.write_sample(d.q(x, c) as i16).map_err(|e| e.to_string())?,
                    (Depth::I24, Some(d)) => w.write_sample(d.q(x, c)).map_err(|e| e.to_string())?,
                    _ => w.write_sample(x).map_err(|e| e.to_string())?,
                }
            }
        }
        w.finalize().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    verify(path, l.len().min(r.len()) as u32, sr, depth)
}

/// Relit l'en-tête : format, canaux, fréquence, profondeur, nombre d'échantillons.
pub fn verify(path: &Path, frames: u32, sr: u32, depth: Depth) -> Result<(), String> {
    let r = hound::WavReader::open(path).map_err(|e| format!("vérification : {e}"))?;
    let s = r.spec();
    let ok = s.channels == 2 && s.sample_rate == sr && s.bits_per_sample == depth.bits() && r.duration() == frames;
    if ok {
        Ok(())
    } else {
        Err(format!("vérification du WAV échouée ({s:?}, {} trames au lieu de {frames})", r.duration()))
    }
}

pub fn peak(l: &[f32], r: &[f32]) -> f32 {
    l.iter().chain(r.iter()).fold(0.0f32, |a, b| a.max(b.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ecrit_et_relit() {
        let dir = std::env::temp_dir().join("acafly-test-wav");
        let _ = std::fs::create_dir_all(&dir);
        let l: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.03).sin() * 0.5).collect();
        for d in [Depth::I16, Depth::I24, Depth::F32] {
            let p = dir.join(format!("t{}.wav", d.bits()));
            write(&p, &l, &l, 44100, d).unwrap();
            let (ch, sr) = crate::dsp::wavetable::read_wav(&p).unwrap();
            assert_eq!(sr, 44100);
            assert_eq!(ch.len(), 2);
            assert!((ch[0][100] - l[100]).abs() < 1e-3);
        }
    }
}
