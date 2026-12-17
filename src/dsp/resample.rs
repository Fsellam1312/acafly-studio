//! Lecture des samples à vitesse variable : interpolation sinc fenêtrée (Kaiser) + mips.
//!
//! - Mips : copies ½, ¼, ⅛… du sample (FIR demi-bande de `oversample`), calculées au chargement.
//! - Lecture : niveau L = ⌊log₂ vitesse⌋, vitesse résiduelle r ∈ [1, 2) ; noyau élargi d'un
//!   facteur r (coupure à la Nyquist de sortie) → timbre continu au passage d'octave.
//!   Sous la hauteur d'origine (vitesse < 1) : niveau 0, noyau à la Nyquist du sample.
//! - Poids normalisés (somme = 1) : pas d'ondulation du continu selon la position fractionnaire.
//! - Bords : zéros (one-shot), ou points du noyau repliés dans la boucle (avant / ping-pong),
//!   pour que la boucle reste continue. Aucune latence (noyau centré sur la position).
//! - Mips calculés en extension périodique : une boucle sur tout le sample reste continue
//!   à tous les niveaux.

use super::oversample;
use std::sync::LazyLock;

/// Nombre maximal de niveaux de mips (hors original) : vitesse ×256.
pub const MAX_MIPS: usize = 8;
/// Résolution de la table du noyau (points par échantillon).
const RES: usize = 1024;
/// Largeur de transition visée (cycles par échantillon de sortie), centrée sur la Nyquist.
const TRANSITION: f64 = 0.16;
/// Points du noyau en live et à l'export (à vitesse ≤ 1 ; jusqu'au double au-dessus).
pub const TAPS_LIVE: usize = 64;
pub const TAPS_EXPORT: usize = 64;

/// Noyau tabulé h(|x|) pour x ∈ [0, demi-largeur], coupure à la Nyquist (h(0) = 1).
pub struct Kernel {
    half: usize,
    table: Vec<f32>,
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term, mut k) = (1.0, 1.0, 1.0);
    while term > 1e-14 * sum {
        term *= (x / (2.0 * k)).powi(2);
        sum += term;
        k += 1.0;
    }
    sum
}

impl Kernel {
    fn new(taps: usize) -> Kernel {
        let half = taps / 2;
        let atten = (8.0 + 2.285 * 2.0 * std::f64::consts::PI * TRANSITION * (taps - 1) as f64).min(140.0);
        let beta = if atten > 50.0 {
            0.1102 * (atten - 8.7)
        } else if atten >= 21.0 {
            0.5842 * (atten - 21.0).powf(0.4) + 0.07886 * (atten - 21.0)
        } else {
            0.0
        };
        let n = half * RES;
        let table = (0..=n + 1)
            .map(|i| {
                let x = i as f64 / RES as f64;
                if x >= half as f64 {
                    return 0.0;
                }
                let px = std::f64::consts::PI * x;
                let sinc = if i == 0 { 1.0 } else { px.sin() / px };
                let r = x / half as f64;
                (sinc * bessel_i0(beta * (1.0 - r * r).sqrt()) / bessel_i0(beta)) as f32
            })
            .collect();
        Kernel { half, table }
    }

    #[inline(always)]
    fn h(&self, x: f32) -> f32 {
        let u = x.abs() * RES as f32;
        let i = u as usize;
        if i >= self.half * RES {
            return 0.0;
        }
        let t = u - i as f32;
        let (a, b) = (self.table[i], self.table[i + 1]);
        a + (b - a) * t
    }
}

static K16: LazyLock<Kernel> = LazyLock::new(|| Kernel::new(16));
static K32: LazyLock<Kernel> = LazyLock::new(|| Kernel::new(32));
static K64: LazyLock<Kernel> = LazyLock::new(|| Kernel::new(64));

/// Noyau pour un nombre de points (16, 32 ou 64 ; arrondi au-dessus).
pub fn kernel(taps: usize) -> &'static Kernel {
    if taps <= 16 {
        &K16
    } else if taps <= 32 {
        &K32
    } else {
        &K64
    }
}

/// Calcule les mips (niveaux 1, 2, …) d'un signal : chaque niveau est le précédent filtré
/// demi-bande puis décimé (l'échantillon m du niveau L est aligné sur m·2^L du niveau 0).
/// Hors de [0, `period`), le signal est prolongé périodiquement (période = fin de boucle
/// maximale du lecteur) : une boucle sur tout le sample reste continue à tous les niveaux.
/// La cascade tourne sur le signal prolongé d'une marge suffisante, puis chaque niveau est rogné.
pub fn build_mips(x: &[f32], period: usize) -> Vec<Vec<f32>> {
    let len = x.len();
    let mut nlev = 0;
    while nlev < MAX_MIPS && (len >> (nlev + 1)) >= 4 {
        nlev += 1;
    }
    if nlev == 0 {
        return Vec::new();
    }
    let period = period.clamp(1, len) as isize;
    let h = &*oversample::COEFS;
    let c = (oversample::TAPS - 1) / 2;
    // coefficients non nuls : centre + impairs (forme demi-bande)
    let hc = h[c];
    let odd: Vec<(usize, f64)> = (1..=c).step_by(2).map(|d| (d, h[c + d])).collect();
    // marge (échantillons du niveau 0) : Σ 81·2^l < 82·2^nlev, multiple de 2^nlev
    let pad = (c + 1) << nlev;
    let ext: Vec<f32> = (0..len + 2 * pad)
        .map(|i| {
            let j = i as isize - pad as isize;
            if j >= 0 && j < period { x[j as usize] } else { x[j.rem_euclid(period) as usize] }
        })
        .collect();
    let mut out: Vec<Vec<f32>> = Vec::new();
    let mut cur = ext;
    for l in 1..=nlev {
        let n = cur.len().div_ceil(2);
        let cl = cur.len() as isize;
        let at = |i: isize| if i >= 0 && i < cl { cur[i as usize] as f64 } else { 0.0 };
        let y: Vec<f32> = (0..n)
            .map(|m| {
                let k = 2 * m as isize;
                let mut acc = hc * at(k);
                for &(d, hd) in &odd {
                    let d = d as isize;
                    acc += hd * (at(k - d) + at(k + d));
                }
                acc as f32
            })
            .collect();
        let off = pad >> l;
        out.push(y[off..off + len.div_ceil(1 << l)].to_vec());
        cur = y;
    }
    out
}

/// Choix du niveau pour une vitesse (en échantillons du niveau 0 par échantillon de sortie).
/// Rend (niveau, échelle du noyau s = 1/max(r, 1), 2^-niveau).
#[inline(always)]
pub fn pick(rate: f64, nlevels: usize) -> (usize, f32, f64) {
    let rate = rate.abs();
    let mut l = 0usize;
    let mut inv = 1.0f64;
    while l + 1 < nlevels && rate * inv >= 2.0 {
        l += 1;
        inv *= 0.5;
    }
    let r = (rate * inv).clamp(1.0, 2.0);
    (l, (1.0 / r) as f32, inv)
}

/// Traitement des points du noyau hors de la zone lue (positions en échantillons du niveau 0).
/// `above` / `below` : replier au-delà de la fin / en deçà du début de boucle (vrai dans le sens
/// de lecture, et des deux côtés une fois la boucle parcourue).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Zero,
    Loop { ls: f64, le: f64, below: bool, above: bool },
    Mirror { ls: f64, le: f64, below: bool, above: bool },
}

impl Edge {
    /// Même bord exprimé dans un niveau (positions × `inv`).
    #[inline(always)]
    pub fn scaled(self, inv: f64) -> Edge {
        match self {
            Edge::Zero => Edge::Zero,
            Edge::Loop { ls, le, below, above } => Edge::Loop { ls: ls * inv, le: le * inv, below, above },
            Edge::Mirror { ls, le, below, above } => Edge::Mirror { ls: ls * inv, le: le * inv, below, above },
        }
    }

    /// Zone [lo, hi) où l'indice se lit tel quel.
    #[inline(always)]
    fn direct(self, len: usize) -> (isize, isize) {
        match self {
            Edge::Zero => (0, len as isize),
            Edge::Loop { ls, le, below, above } | Edge::Mirror { ls, le, below, above } => (
                if below { ls.ceil() as isize } else { 0 },
                if above { (le.ceil() as isize).min(len as isize) } else { len as isize },
            ),
        }
    }

    /// Indice lu pour le point j (None : zéro).
    #[inline(always)]
    fn map(self, j: isize, len: usize) -> Option<usize> {
        let jf = j as f64;
        let p = match self {
            Edge::Zero => jf,
            Edge::Loop { ls, le, below, above } => {
                let l = le - ls;
                if l >= 1.0 && ((above && jf >= le) || (below && jf < ls)) {
                    (ls + (jf - ls).rem_euclid(l)).round()
                } else {
                    jf
                }
            }
            Edge::Mirror { ls, le, below, above } => {
                let l = le - ls;
                if l >= 1.0 && ((above && jf > le) || (below && jf < ls)) {
                    let t = (jf - ls).rem_euclid(2.0 * l);
                    (ls + if t <= l { t } else { 2.0 * l - t }).round()
                } else {
                    jf
                }
            }
        };
        if p >= 0.0 && (p as usize) < len {
            Some(p as usize)
        } else {
            None
        }
    }
}

/// Lit `C` canaux du même niveau à la position `pos` (en échantillons de ce niveau),
/// noyau à l'échelle `s` (∈ [½, 1]) ; `edge` déjà exprimé dans ce niveau.
#[inline(always)]
pub fn read<const C: usize>(k: &Kernel, ch: [&[f32]; C], pos: f64, s: f32, edge: Edge) -> [f32; C] {
    let len = ch[0].len();
    let hw = k.half as f64 / s as f64;
    let j0 = (pos - hw).floor() as isize + 1;
    let j1 = (pos + hw).floor() as isize;
    let mut acc = [0.0f32; C];
    let mut wsum = 0.0f32;
    let mut d = ((j0 as f64 - pos) * s as f64) as f32;
    let (lo, hi) = edge.direct(len);
    if j0 >= lo && j1 < hi {
        for j in j0 as usize..=j1 as usize {
            let w = k.h(d);
            wsum += w;
            for c in 0..C {
                acc[c] += w * ch[c][j];
            }
            d += s;
        }
    } else {
        for j in j0..=j1 {
            let w = k.h(d);
            wsum += w;
            let m = if j >= lo && j < hi { Some(j as usize) } else { edge.map(j, len) };
            if let Some(m) = m {
                for c in 0..C {
                    acc[c] += w * ch[c][m];
                }
            }
            d += s;
        }
    }
    if wsum > 1e-6 {
        let g = 1.0 / wsum;
        for a in acc.iter_mut() {
            *a *= g;
        }
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sinus(f: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| (2.0 * std::f64::consts::PI * f * i as f64).sin() as f32).collect()
    }

    #[test]
    fn identite_a_vitesse_un() {
        let x = sinus(0.1234, 4000);
        for taps in [16, 32, 64] {
            let k = kernel(taps);
            for i in 100..3900 {
                let [y] = read(k, [&x], i as f64, 1.0, Edge::Zero);
                assert!((y - x[i]).abs() < 1e-6, "{taps} points, {i} : {y} au lieu de {}", x[i]);
            }
        }
    }

    #[test]
    fn sinus_interpole_exact() {
        // sinus 0,3 cycle/échantillon (14,4 kHz à 48 kHz), lu à des positions fractionnaires
        let f = 0.3;
        let x = sinus(f, 8000);
        for (taps, tol) in [(16, 2e-2), (32, 1e-3), (64, 1e-5)] {
            let k = kernel(taps);
            let mut e = 0.0f64;
            for m in 0..2000 {
                let pos = 1000.0 + m as f64 * 1.37;
                let [y] = read(k, [&x], pos, 1.0, Edge::Zero);
                e = e.max((y as f64 - (2.0 * std::f64::consts::PI * f * pos).sin()).abs());
            }
            assert!(e < tol, "{taps} points : écart {e}");
        }
    }

    #[test]
    fn mips_alignes_et_continus_entre_niveaux() {
        // sinus grave : niveau 0 lu à r = 2 ≈ niveau 1 lu à r = 1 (même position absolue)
        let x = sinus(0.01, 20000);
        let m = build_mips(&x, x.len());
        assert!(m.len() >= 6);
        assert_eq!(m[0].len(), 10000);
        let k = kernel(64);
        for i in 0..500 {
            let pos0 = 5000.0 + i as f64 * 3.3;
            let [a] = read(k, [&x], pos0, 0.5, Edge::Zero);
            let [b] = read(k, [&m[0]], pos0 * 0.5, 1.0, Edge::Zero);
            assert!((a - b).abs() < 1e-4, "{pos0} : {a} / {b}");
        }
        // pick : bascule au bon endroit
        assert_eq!(pick(1.99, 9).0, 0);
        assert_eq!(pick(2.0, 9).0, 1);
        assert_eq!(pick(0.5, 9), (0, 1.0, 1.0));
        assert_eq!(pick(1000.0, 3).0, 2);
    }

    #[test]
    fn bords_a_zero() {
        let x = vec![1.0f32; 100];
        let [y] = read(kernel(16), [&x], -50.0, 1.0, Edge::Zero);
        assert_eq!(y, 0.0);
        let [y] = read(kernel(16), [&x], 50.5, 1.0, Edge::Zero);
        assert!((y - 1.0).abs() < 1e-6);
    }

    #[test]
    fn boucles_continues() {
        // sinus de période 100 ; boucle [200, 700) = 5 périodes exactes : lire en traversant
        // la fin de boucle doit donner le sinus continu (boucle avant), et un ping-pong doit
        // rester continu au rebond (valeur et pente miroir).
        let x = sinus(0.01, 1000);
        let k = kernel(64);
        let e = Edge::Loop { ls: 200.0, le: 700.0, below: true, above: true };
        let mut err = 0.0f64;
        for m in 0..400 {
            let pos = 650.0 + m as f64 * 0.237; // 650 → 745, repli au-delà de 700
            let pv = if pos >= 700.0 { pos - 500.0 } else { pos };
            let [y] = read(k, [&x], pv, 1.0, e);
            err = err.max((y as f64 - (2.0 * std::f64::consts::PI * 0.01 * pos).sin()).abs());
        }
        assert!(err < 1e-4, "boucle avant : écart {err}");
        // ping-pong : aller jusqu'à 700 puis retour ; la sortie doit rester continue
        // (pas ≈ 2π·0,01·0,237 ≈ 0,015 entre deux lectures, jamais de saut au rebond)
        let e = Edge::Mirror { ls: 200.0, le: 700.0, below: true, above: true };
        let mut prev: Option<f32> = None;
        for m in 0..400 {
            let t = 650.0 + m as f64 * 0.237;
            let pos = if t > 700.0 { 1400.0 - t } else { t };
            let [y] = read(k, [&x], pos, 1.0, e);
            if let Some(p) = prev {
                assert!((y - p).abs() < 0.04, "saut {p} -> {y} en {pos}");
            }
            prev = Some(y);
        }
        // sans repli (Zero), la fin du sample tomberait à zéro : c'est ce qu'on évite
        let [z] = read(k, [&x], 999.0, 1.0, Edge::Loop { ls: 0.0, le: 1000.0, below: true, above: true });
        assert!((z as f64 - (2.0 * std::f64::consts::PI * 0.01 * 999.0).sin()).abs() < 1e-4, "{z}");
    }
}
