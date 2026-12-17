//! Banc de mesure de la qualité audio (étape M du lot Qualité).
//!
//! Rien ici ne tourne dans l'appli : uniquement des tests.
//! - `analyse_*` (tests normaux) : valident l'analyseur lui-même sur des signaux connus.
//! - `mesure_qualite` (ignoré) : aliasing, couverture harmonique, empreintes des presets.
//!   `cargo test --release mesure_qualite -- --ignored --nocapture`
//!   Écrit `ACAFLY_MESURE` (défaut `target/qualite/mesure.json`) ; si `ACAFLY_REF`
//!   pointe vers une mesure précédente, affiche les écarts.
//! - `bench_cpu` (ignoré) : voix tenables en temps réel (48 kHz, buffer 128).
//!   `cargo test --release bench_cpu -- --ignored --nocapture`
//! - Profil de qualité des deux bancs : `ACAFLY_PROFIL` = maximale (défaut), econome, export.

#![cfg(test)]

use super::fx::{make, FxCtx};
use super::patch::{builtin_table, factory_presets, ModDst, ModRow, Patch, SampleData, TableRef};
use super::resample::{TAPS_EXPORT, TAPS_LIVE};
use crate::seq::engine::StereoSample;
use crate::seq::model::SamplerSettings;
use crate::seq::sampler::SamplerState;
use super::synth::{render_note, PreparedPatch, Synth};
use crate::params::{pid, FxType, ModSrc};
use rustfft::{num_complex::Complex32, FftPlanner};
use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::sync::Arc;

const SR: f32 = 48000.0;
const N: usize = 65536;
/// Bande audible retenue pour la mesure principale.
const AUDIBLE: f64 = 20000.0;
/// Tolérance autour de chaque harmonique (bins) : lobe principal Blackman-Harris = ±4.
const TOL: i64 = 6;
/// Désaccord des notes mesurées (cents) : évite les rapports rationnels avec SR,
/// pour lesquels le repliement retombe sur les harmoniques et devient invisible.
const DESACCORD_CT: f64 = 7.0;

/// Résultat d'analyse d'un signal périodique de fondamentale connue.
#[derive(Debug, Clone, Copy)]
struct Analyse {
    /// énergie hors harmoniques / énergie harmonique, 20 Hz..20 kHz (dB)
    alias_20k: f64,
    /// idem jusqu'à Nyquist (dB), pour information
    alias_full: f64,
    /// part des harmoniques attendues (< min(20 kHz, Nyquist)) présentes à −6 dB près
    /// de la référence en 1/h (scie) ; NaN si pas de référence
    harm_presentes: f64,
    /// énergie des harmoniques ≥ 2 / énergie idéale 1/h² (dB) ; NaN si pas de référence
    couverture_db: f64,
    /// crête du segment analysé (dBFS) : détecte un rendu muet
    crete_db: f64,
    /// écart de hauteur de la fondamentale (cents), 1re et 2e moitié du segment
    justesse1_ct: f64,
    justesse2_ct: f64,
}

fn blackman_harris(n: usize) -> Vec<f32> {
    let (a0, a1, a2, a3) = (0.35875, 0.48829, 0.14128, 0.01168);
    (0..n)
        .map(|i| {
            let x = 2.0 * PI * i as f64 / (n - 1) as f64;
            (a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos()) as f32
        })
        .collect()
}

/// Spectre de puissance (N/2+1 bins) des N premiers échantillons.
fn power_spectrum(x: &[f32]) -> Vec<f64> {
    spectre(x, N)
}

fn spectre(x: &[f32], n: usize) -> Vec<f64> {
    assert!(x.len() >= n, "signal trop court : {}", x.len());
    let w = blackman_harris(n);
    let mut buf: Vec<Complex32> = x[..n].iter().zip(&w).map(|(s, w)| Complex32::new(s * w, 0.0)).collect();
    FftPlanner::<f32>::new().plan_fft_forward(n).process(&mut buf);
    buf[..=n / 2].iter().map(|c| (c.re as f64).powi(2) + (c.im as f64).powi(2)).collect()
}

/// Écart (cents) entre la fondamentale mesurée sur `x` (pic + interpolation parabolique) et `f0`.
fn justesse_ct(x: &[f32], f0: f64) -> f64 {
    let n = x.len().next_power_of_two() / if x.len().is_power_of_two() { 1 } else { 2 };
    let ps = spectre(x, n);
    let df = SR as f64 / n as f64;
    let lo = ((f0 * 0.94 / df) as usize).max(1);
    let hi = ((f0 * 1.06 / df) as usize + 1).min(ps.len() - 2);
    let k = (lo..=hi).max_by(|&a, &b| ps[a].partial_cmp(&ps[b]).unwrap()).unwrap();
    let (a, b, c) = (ps[k - 1].max(1e-30).ln(), ps[k].max(1e-30).ln(), ps[k + 1].max(1e-30).ln());
    let d = if (a - 2.0 * b + c).abs() > 1e-12 { 0.5 * (a - c) / (a - 2.0 * b + c) } else { 0.0 };
    1200.0 * (((k as f64 + d) * df) / f0).log2()
}

/// `ideal_saw` : compare les harmoniques à une scie idéale (amplitude 1/h).
fn analyse(x: &[f32], f0: f64, ideal_saw: bool) -> Analyse {
    let ps = power_spectrum(x);
    let df = SR as f64 / N as f64;
    let nyq = SR as f64 / 2.0;
    let lo_bin = (20.0 / df).ceil() as usize;
    let audible_bin = ((AUDIBLE.min(nyq)) / df) as usize;
    let mut is_harm = vec![false; ps.len()];
    let mut harm_e: Vec<f64> = Vec::new();
    let mut h = 1;
    while h as f64 * f0 < nyq {
        let c = (h as f64 * f0 / df).round() as i64;
        let mut e = 0.0;
        for b in (c - TOL).max(0)..=(c + TOL).min(ps.len() as i64 - 1) {
            is_harm[b as usize] = true;
            e += ps[b as usize];
        }
        harm_e.push(e);
        h += 1;
    }
    let (mut h20, mut n20, mut hall, mut nall) = (0.0, 0.0, 0.0, 0.0);
    for b in lo_bin..ps.len() {
        let (hh, nn) = if is_harm[b] { (ps[b], 0.0) } else { (0.0, ps[b]) };
        hall += hh;
        nall += nn;
        if b <= audible_bin {
            h20 += hh;
            n20 += nn;
        }
    }
    let db = |a: f64, b: f64| 10.0 * (a.max(1e-30) / b.max(1e-30)).log10();
    let (mut presentes, mut couverture) = (f64::NAN, f64::NAN);
    if ideal_saw && !harm_e.is_empty() {
        let e1 = harm_e[0].max(1e-30);
        let limit = AUDIBLE.min(nyq);
        let (mut ok, mut tot, mut got, mut want) = (0usize, 0usize, 0.0, 0.0);
        for (i, &e) in harm_e.iter().enumerate().skip(1) {
            let hh = (i + 1) as f64;
            if hh * f0 >= limit {
                break;
            }
            let ideal = 1.0 / (hh * hh);
            tot += 1;
            if e / e1 >= ideal / 4.0 {
                ok += 1;
            }
            got += e / e1;
            want += ideal;
        }
        if tot > 0 {
            presentes = ok as f64 / tot as f64;
            couverture = db(got, want);
        }
    }
    let pk = x[..N].iter().fold(0.0f32, |a, b| a.max(b.abs())) as f64;
    let (j1, j2) = if pk > 1e-6 { (justesse_ct(&x[..N / 2], f0), justesse_ct(&x[N / 2..N], f0)) } else { (f64::NAN, f64::NAN) };
    Analyse { alias_20k: db(n20, h20), alias_full: db(nall, hall), harm_presentes: presentes, couverture_db: couverture, crete_db: 20.0 * pk.max(1e-12).log10(), justesse1_ct: j1, justesse2_ct: j2 }
}

fn note_hz(n: f64) -> f64 {
    440.0 * 2f64.powf((n - 69.0) / 12.0)
}

/// Patch nu : osc A seul, unisson 1, phase 0, filtres coupés, pas de FX.
fn patch_nu(table: &str, frame_pos: f32) -> Patch {
    let mut p = Patch::default();
    p.tables[0] = builtin_table(table);
    p.table_refs[0] = TableRef::Builtin(table.into());
    p.set("A.wtpos", frame_pos);
    p.set("A.smooth", 0.0);
    p.set("A.uni", 1.0);
    p.set("A.rand", 0.0);
    p.set("A.phase", 0.0);
    p.set("A.fine", DESACCORD_CT as f32);
    p.set("B.fine", DESACCORD_CT as f32);
    p.set("filt1.on", 0.0);
    p.set("filt2.on", 0.0);
    p.fx.clear();
    p.mods.clear();
    p
}

/// Saw de Basic Shapes (frame 2 sur 4).
fn patch_scie() -> Patch {
    patch_nu("Basic Shapes", 2.0 / 3.0)
}

/// Profil de qualité mesuré (`ACAFLY_PROFIL`).
fn profil_banc() -> super::Profil {
    match std::env::var("ACAFLY_PROFIL").as_deref() {
        Ok("export") => super::Profil::EXPORT,
        Ok("econome") => super::Profil::ECONOME,
        _ => super::Profil::MAXIMALE,
    }
}

/// Rend la partie tenue d'une note (attaque et relâchement exclus).
fn tenue(p: &Patch, note: u8) -> Vec<f32> {
    tenue_os(p, note, true)
}

/// Idem, en choisissant le suréchantillonnage ×2 des sources.
fn tenue_os(p: &Patch, note: u8, os: bool) -> Vec<f32> {
    tenue_cfg(p, note, os, TAPS_LIVE)
}

/// Idem, en choisissant aussi la qualité de lecture des samples.
fn tenue_cfg(p: &Patch, note: u8, os: bool, taps: usize) -> Vec<f32> {
    let mut s = Synth::new(SR, PreparedPatch::new(p.clone(), SR, true));
    s.set_oversample(os);
    let q = profil_banc();
    s.set_profil(q);
    // Économe : 32 points partout ; sinon le réglage demandé (live / export)
    s.set_sinc_taps(if q == super::Profil::ECONOME { q.taps } else { taps });
    let skip = (0.25 * SR) as usize;
    let total = skip + N;
    let mut out = Vec::with_capacity(total + 128);
    let (mut l, mut r) = (vec![0.0f32; 128], vec![0.0f32; 128]);
    s.note_on(note, 1.0);
    while out.len() < total {
        s.process(&mut l, &mut r);
        out.extend_from_slice(&l);
    }
    out[skip..skip + N].to_vec()
}

/// Cas avec warp : mesuré avec le ×2 (clé `key`) et sans (clé `<famille>_sans2x.<note>`).
fn put_warp(m: &mut BTreeMap<String, f64>, key: &str, p: &Patch, note: u8, f0: f64) {
    put(m, key, &analyse(&tenue_os(p, note, true), f0, false));
    let (fam, n) = key.split_once('.').unwrap();
    put(m, &format!("{fam}_sans2x.{n}"), &analyse(&tenue_os(p, note, false), f0, false));
}

fn put(m: &mut BTreeMap<String, f64>, key: &str, a: &Analyse) {
    m.insert(format!("{key}.alias20k_db"), a.alias_20k);
    m.insert(format!("{key}.aliasfull_db"), a.alias_full);
    m.insert(format!("{key}.crete_db"), a.crete_db);
    if a.justesse1_ct.is_finite() {
        m.insert(format!("{key}.justesse1_ct"), a.justesse1_ct);
        m.insert(format!("{key}.justesse2_ct"), a.justesse2_ct);
    }
    if a.harm_presentes.is_finite() {
        m.insert(format!("{key}.harm_presentes"), a.harm_presentes);
        m.insert(format!("{key}.couverture_db"), a.couverture_db);
    }
}

/// Scie additive idéale de période exacte `period` échantillons, harmoniques < 20 kHz.
fn scie_additive(period: usize, len: usize) -> Vec<f32> {
    scie_additive_sr(period, len, SR)
}

/// Idem pour un sample enregistré à `sr`.
fn scie_additive_sr(period: usize, len: usize, sr: f32) -> Vec<f32> {
    let f0 = sr as f64 / period as f64;
    let hmax = (AUDIBLE / f0) as usize;
    let mut cycle = vec![0.0f64; period];
    for h in 1..=hmax {
        for (i, c) in cycle.iter_mut().enumerate() {
            *c += (2.0 * PI * h as f64 * i as f64 / period as f64).sin() / h as f64;
        }
    }
    let pk = cycle.iter().fold(0.0f64, |a, b| a.max(b.abs()));
    (0..len).map(|i| (cycle[i % period] / pk * 0.8) as f32).collect()
}

fn mesures() -> BTreeMap<String, f64> {
    let mut m = BTreeMap::new();

    // 1. Scie wavetable, balayage chromatique
    let scie = patch_scie();
    for n in 24..=108u8 {
        let a = analyse(&tenue(&scie, n), note_hz(n as f64 + DESACCORD_CT / 100.0), true);
        put(&mut m, &format!("scie.n{n:03}"), &a);
    }

    // 2. Warps : Sync, FM par B (B = sinus, muet), sur sinus et scie
    for (nom, mode, amt) in [("sync", 1.0, 0.7), ("fm_b", 13.0, 0.5), ("pd", 12.0, 0.8)] {
        let mut p = if mode == 13.0 { patch_nu("Sine", 0.0) } else { patch_scie() };
        p.set("A.warp1", mode);
        p.set("A.warp1amt", amt);
        if mode == 13.0 {
            p.tables[1] = builtin_table("Sine");
            p.table_refs[1] = TableRef::Builtin("Sine".into());
            p.set("B.on", 1.0);
            p.set("B.level", 0.0);
            p.set("B.uni", 1.0);
            p.set("B.rand", 0.0);
        }
        for n in [60u8, 84, 96] {
            put_warp(&mut m, &format!("warp_{nom}.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
    }

    // 2b. FM entre oscillateurs : B une quinte juste au-dessus (3:2 exact → spectre harmonique
    //     de f_A/2), et FM mutuelle A<->B (même hauteur). PWM sur la scie.
    {
        let fm = |mutuelle: bool, quinte: bool| {
            let mut p = patch_nu("Sine", 0.0);
            p.set("A.warp1", 13.0);
            p.set("A.warp1amt", 0.5);
            p.tables[1] = builtin_table("Sine");
            p.table_refs[1] = TableRef::Builtin("Sine".into());
            p.set("B.on", 1.0);
            p.set("B.level", 0.0);
            p.set("B.uni", 1.0);
            p.set("B.rand", 0.0);
            if quinte {
                // 7 demi-tons tempérés + 1,955 ct = rapport 3:2 exact
                p.set("B.semi", 7.0);
                p.set("B.fine", (DESACCORD_CT + 1200.0 * 1.5f64.log2() - 700.0) as f32);
            }
            if mutuelle {
                // indice modéré : au-delà, la boucle devient chaotique (non périodique, non mesurable)
                p.set("A.warp1amt", 0.1);
                p.set("B.warp1", 15.0);
                p.set("B.warp1amt", 0.1);
            }
            p
        };
        for (nom, mutuelle, quinte, div) in [("fm_b_quinte", false, true, 2.0), ("fm_mutuelle", true, false, 1.0)] {
            let p = fm(mutuelle, quinte);
            for n in [60u8, 84, 96] {
                put_warp(&mut m, &format!("warp_{nom}.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0) / div);
            }
        }
        let mut p = patch_scie();
        p.set("A.warp1", 5.0);
        p.set("A.warp1amt", 0.6);
        for n in [60u8, 84, 96] {
            put_warp(&mut m, &format!("warp_pwm.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
        let mut p = patch_scie();
        p.set("A.warp1", 8.0);
        p.set("A.warp1amt", 0.3);
        for n in [60u8, 84, 96] {
            put_warp(&mut m, &format!("warp_flip.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
        // PWM sur une table cosinus (vaut 1 en phase 0) : la fenêtre crée de vrais sauts
        let mut p = patch_nu("Sine", 0.0);
        let cos: Vec<f32> = (0..super::wavetable::FRAME).map(|i| (2.0 * PI * i as f64 / super::wavetable::FRAME as f64).cos() as f32).collect();
        p.tables[0] = super::wavetable::Wavetable::new("cos", vec![cos]);
        p.set("A.warp1", 5.0);
        p.set("A.warp1amt", 0.6);
        for n in [60u8, 84, 96] {
            put_warp(&mut m, &format!("warp_pwm_cos.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
    }

    // 2c. Scie seule sur C pendant que A (muet) porte un warp : la voix passe en ×2 ;
    //     C doit garder toutes ses harmoniques et ne pas replier davantage (comparer à `scie.*`).
    {
        let mut p = patch_scie();
        p.set("A.level", 0.0);
        p.set("A.warp1", 1.0);
        p.set("A.warp1amt", 0.5);
        p.tables[2] = builtin_table("Basic Shapes");
        p.table_refs[2] = TableRef::Builtin("Basic Shapes".into());
        for (k, v) in [("on", 1.0), ("wtpos", 2.0 / 3.0), ("smooth", 0.0), ("uni", 1.0), ("rand", 0.0), ("phase", 0.0), ("fine", DESACCORD_CT as f32)] {
            p.set(&format!("C.{k}"), v);
        }
        for n in [36u8, 48, 72, 96, 108] {
            let a = analyse(&tenue(&p, n), note_hz(n as f64 + DESACCORD_CT / 100.0), true);
            put(&mut m, &format!("scie_c_voix_x2.n{n:03}"), &a);
        }
    }

    // 3. Oscillateur Sample : scie additive 187,5 Hz (période 256), racine 60, boucle exacte
    {
        let data = scie_additive(256, 256 * 1500);
        let mut p = patch_nu("Sine", 0.0);
        p.samples[0] = Some(Arc::new(SampleData::new("scie".into(), data, SR)));
        p.set("A.type", 1.0);
        p.set("A.sroot", 60.0);
        p.set("A.sloop", 1.0);
        p.set("A.sls", 0.0);
        p.set("A.sle", 1.0);
        p.set("A.sxf", 0.0);
        for (semi, n) in [(-12i32, 48u8), (0, 60), (7, 67), (12, 72), (19, 79), (24, 84), (36, 96)] {
            let f0 = 187.5 * 2f64.powf((semi as f64 + DESACCORD_CT / 100.0) / 12.0);
            let nom = if semi < 0 { format!("m{:02}", -semi) } else { format!("p{semi:02}") };
            put(&mut m, &format!("sample.{nom}"), &analyse(&tenue_cfg(&p, n, true, TAPS_LIVE), f0, true));
            put(&mut m, &format!("sample_export.{nom}"), &analyse(&tenue_cfg(&p, n, true, TAPS_EXPORT), f0, true));
        }
        // sample à 44,1 kHz joué à 48 kHz (période 256 à 44,1 kHz : 172,27 Hz)
        let data = scie_additive_sr(256, 256 * 1400, 44100.0);
        p.samples[0] = Some(Arc::new(SampleData::new("scie441".into(), data, 44100.0)));
        for (semi, n) in [(0i32, 60u8), (12, 72), (24, 84)] {
            let f0 = 44100.0 / 256.0 * 2f64.powf((semi as f64 + DESACCORD_CT / 100.0) / 12.0);
            put(&mut m, &format!("sample441.p{semi:02}"), &analyse(&tenue_cfg(&p, n, true, TAPS_LIVE), f0, true));
            put(&mut m, &format!("sample441_export.p{semi:02}"), &analyse(&tenue_cfg(&p, n, true, TAPS_EXPORT), f0, true));
        }
    }

    // 3b. Sampler du séquenceur : même scie, boucle exacte (fin = période × k), note tenue
    {
        let mut l = scie_additive(256, 256 * 1500);
        l.extend_from_slice(&[0.0; 3]); // bornes du sampler : n = len − 3
        let smp = StereoSample::new("scie".into(), l.clone(), l, SR);
        let set = SamplerSettings {
            root: 60,
            tune: (DESACCORD_CT / 100.0) as f32,
            level: 1.0,
            start: 0.0,
            end: 1.0,
            looped: true,
            loop_start: 0.0,
            attack: 0.001,
            decay: 0.1,
            sustain: 1.0,
            release: 0.1,
            glide: 0.0,
            mono: false,
            ..Default::default()
        };
        for (semi, key) in [(-12i32, 48u8), (0, 60), (7, 67), (24, 84), (36, 96)] {
            let f0 = 187.5 * 2f64.powf((semi as f64 + DESACCORD_CT / 100.0) / 12.0);
            let nom = if semi < 0 { format!("m{:02}", -semi) } else { format!("p{semi:02}") };
            for (suf, taps) in [("", profil_banc().taps), ("_export", TAPS_EXPORT)] {
                let mut st = SamplerState::default();
                st.note_on(&set, &smp, SR, key, 1.0);
                let skip = (0.25 * SR) as usize;
                let mut out = Vec::with_capacity(skip + N + 128);
                let (mut bl, mut br) = (vec![0.0f32; 128], vec![0.0f32; 128]);
                while out.len() < skip + N {
                    st.process(&set, Some(&smp), SR, taps, &mut bl, &mut br);
                    out.extend_from_slice(&bl);
                }
                put(&mut m, &format!("sampler{suf}.{nom}"), &analyse(&out[skip..skip + N], f0, true));
            }
        }
        // pads de kit (one-shot, accordés)
        let smp = Arc::new(smp);
        for (semi, nom) in [(-12i32, "m12"), (0, "p00"), (7, "p07"), (24, "p24")] {
            let f0 = 187.5 * 2f64.powf(semi as f64 / 12.0);
            for (suf, taps) in [("", profil_banc().taps), ("_export", TAPS_EXPORT)] {
                let skip = (0.25 * SR) as usize;
                let out = crate::seq::engine::rendu_pad(smp.clone(), semi as f32, SR, taps, skip + N);
                put(&mut m, &format!("kit{suf}.{nom}"), &analyse(&out[skip..skip + N], f0, true));
            }
        }
    }

    // 4. Drive du filtre de voix (LP 24 ouvert, drive à fond) sur sinus
    {
        let mut p = patch_nu("Sine", 0.0);
        p.set("filt1.on", 1.0);
        p.set("filt1.type", 1.0);
        p.set("filt1.cutoff", 20000.0);
        p.set("filt1.drive", 1.0);
        for n in [72u8, 84, 96] {
            put_warp(&mut m, &format!("filtre_drive.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
        // drive à mi-course
        p.set("filt1.drive", 0.4);
        for n in [84u8, 96] {
            put_warp(&mut m, &format!("filtre_drive40.n{n:03}"), &p, n, note_hz(n as f64 + DESACCORD_CT / 100.0));
        }
    }

    // 4b. Ladder LP 24 / Diode LP : saturation dans la boucle, résonance forte, coupure ouverte
    //     au-dessus de la note (la note traverse la saturation à plein niveau)
    for (kind, nom) in [(9.0f32, "ladder"), (11.0, "diode")] {
        for (src, res, fmul, suf) in [("Sine", 0.7f32, 1.5f64, ""), ("Sine", 0.97, 1.0, "_reso"), ("scie", 0.9, 3.0, "_scie")] {
            let mut p = if src == "scie" { patch_scie() } else { patch_nu("Sine", 0.0) };
            p.set("filt1.on", 1.0);
            p.set("filt1.type", kind);
            p.set("filt1.res", res);
            for n in [72u8, 84, 96] {
                let f0 = note_hz(n as f64 + DESACCORD_CT / 100.0);
                p.set("filt1.cutoff", (f0 * fmul).min(20000.0) as f32);
                put_warp(&mut m, &format!("filtre_{nom}{suf}.n{n:03}"), &p, n, f0);
            }
        }
    }

    // 4c. Scie + Distortion Tube dans le rack du preset (drive 40 %)
    {
        let mut p = patch_scie();
        let mut pv: Vec<f32> = FxType::Distortion.params().iter().map(|d| d.def).collect();
        pv[0] = 0.0;
        pv[1] = 0.4;
        p.fx = vec![super::patch::FxSlot { id: 1, kind: FxType::Distortion, on: true, p: pv }];
        for n in [72u8, 84, 96] {
            let f0 = note_hz(n as f64 + DESACCORD_CT / 100.0);
            put_warp(&mut m, &format!("rack_dist_scie.n{n:03}"), &p, n, f0);
        }
    }

    // 5. Distortion FX, drive à fond, sur sinus pur 1 kHz et 5 kHz (période entière)
    {
        let defs = FxType::Distortion.params();
        let modes = crate::params::DIST_MODES;
        let noms = ["tube", "softclip", "hardclip", "diode1", "diode2", "fold", "foldsin", "zerosq", "downsample", "asym", "rectify", "overdrive", "bitcrush"];
        for (mode, nom) in noms.iter().enumerate() {
            for (drive, suf) in [(1.0f32, ""), (0.4, "_d40")] {
            for f0 in [1000.0 * 1.0137f64, 4800.0 * 1.0137] {
                let mut pv: Vec<f32> = defs.iter().map(|d| d.def).collect();
                pv[0] = mode as f32;
                pv[1] = drive;
                let mut fx = make(FxType::Distortion, SR);
                let ctx = FxCtx { sr: SR, bpm: 120.0, dist_x8: profil_banc().dist_x8 };
                let len = N + 4096;
                let mut l: Vec<f32> = (0..len).map(|i| (0.5 * (2.0 * PI * i as f64 * f0 / SR as f64).sin()) as f32).collect();
                let mut r = l.clone();
                for (cl, cr) in l.chunks_mut(128).zip(r.chunks_mut(128)) {
                    fx.process(&pv, cl, cr, &ctx);
                }
                let a = analyse(&l[4096..], f0, false);
                put(&mut m, &format!("dist_{nom}{suf}.f{:05}", f0 as u32), &a);
                let _ = modes[mode];
            }
            }
        }
    }

    // 7. Paliers de modulation : LFO 1 (sinus, f0/8) vers une destination. Tout ce qui est
    //    légitime est harmonique de f0/8 ; les paliers (blocs de 16 échantillons, 3 kHz)
    //    donnent des raies hors harmoniques, comptées comme repli.
    {
        let n = 60u8;
        let f0 = note_hz(n as f64 + DESACCORD_CT / 100.0);
        let cas: [(&str, &str, f32, bool); 5] = [
            ("niveau", "A.level", 0.3, false),
            ("pan", "A.pan", 0.4, false),
            ("wtpos", "A.wtpos", 0.15, false),
            ("coupure", "filt1.cutoff", 0.15, true),
            ("pitch", "A.fine", 0.05, false),
        ];
        for (nom, dst, amt, scie) in cas {
            let mut p = if scie || dst == "A.wtpos" { patch_scie() } else { patch_nu("Sine", 0.0) };
            if dst == "A.wtpos" {
                p.set("A.wtpos", 0.5);
                // réglage par défaut : Smooth allumé (Smooth coupé : ligne `paliers_wtpos_sans_smooth`)
                p.set("A.smooth", 1.0);
            }
            if scie {
                p.set("filt1.on", 1.0);
                p.set("filt1.type", 0.0);
                p.set("filt1.cutoff", 3000.0);
            }
            let div = 8.0;
            p.set("lfo1.sync", 0.0);
            p.set("lfo1.rate", (f0 / div) as f32);
            p.set("lfo1.shape", 0.0);
            p.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(pid(dst)), amt, bipolar: true, aux: None, curve: 0.0, bypass: false });
            put(&mut m, &format!("paliers_{nom}.n{n:03}"), &analyse(&tenue(&p, n), f0 / div, false));
            if dst == "A.wtpos" {
                p.set("A.smooth", 0.0);
                put(&mut m, &format!("paliers_{nom}_sans_smooth.n{n:03}"), &analyse(&tenue(&p, n), f0 / div, false));
            }
        }
    }

    // 6. Empreintes de tous les presets d'usine (note 48, 1 s tenue)
    for p in factory_presets() {
        let (l, r) = render_note(&p, SR, 48, 0.9, 1.0, 3.0, 120.0);
        let n = l.len().max(1) as f64;
        let pk = l.iter().chain(&r).fold(0.0f32, |a, b| a.max(b.abs())) as f64;
        let rms = (l.iter().chain(&r).map(|x| (*x as f64).powi(2)).sum::<f64>() / (2.0 * n)).sqrt();
        let dc = l.iter().map(|x| *x as f64).sum::<f64>() / n;
        let mut seg = l.clone();
        seg.resize(N.max(seg.len()), 0.0);
        let ps = power_spectrum(&seg);
        let df = SR as f64 / N as f64;
        let tot: f64 = ps.iter().sum();
        let cent = ps.iter().enumerate().map(|(i, e)| i as f64 * df * e).sum::<f64>() / tot.max(1e-30);
        let key = format!("preset.{}", p.name.replace(' ', "_"));
        m.insert(format!("{key}.crete_db"), 20.0 * pk.max(1e-12).log10());
        m.insert(format!("{key}.rms_db"), 20.0 * rms.max(1e-12).log10());
        m.insert(format!("{key}.dc"), dc);
        m.insert(format!("{key}.centroide_hz"), cent);
        m.insert(format!("{key}.duree_s"), n / SR as f64);
    }
    m
}

fn resume(m: &BTreeMap<String, f64>) {
    let scie: Vec<(u32, f64, f64, f64)> = (24..=108u32)
        .map(|n| {
            let k = format!("scie.n{n:03}");
            (n, m[&format!("{k}.alias20k_db")], m[&format!("{k}.harm_presentes")], m[&format!("{k}.couverture_db")])
        })
        .collect();
    println!("\n=== Scie wavetable (note : aliasing <20k dB | harmoniques présentes | couverture dB) ===");
    for (n, a, h, c) in &scie {
        println!("  {:>4} ({n:3})  {a:8.1}  {:5.1} %  {c:6.2}", crate::util::note_name(*n as i32), h * 100.0);
    }
    let pire = scie.iter().cloned().fold(f64::MIN, |a, s| a.max(s.1));
    let (hmin, hmax) = scie.iter().fold((f64::MAX, f64::MIN), |(a, b), s| (a.min(s.2), b.max(s.2)));
    println!("  -> pire aliasing {pire:.1} dB ; harmoniques présentes de {:.0} % à {:.0} %", hmin * 100.0, hmax * 100.0);
    println!("\n=== Autres cas (aliasing <20k dB | pleine bande dB | couverture dB | crête dB | justesse ct 1re/2e moitié) ===");
    for (k, v) in m.iter().filter(|(k, _)| k.ends_with(".alias20k_db") && !k.starts_with("scie.")) {
        let base = k.trim_end_matches(".alias20k_db");
        let full = m[&format!("{base}.aliasfull_db")];
        let cov = m.get(&format!("{base}.couverture_db")).map(|c| format!("{c:6.2}")).unwrap_or_else(|| "     -".into());
        let pk = m[&format!("{base}.crete_db")];
        let j = |s: &str| m.get(&format!("{base}.justesse{s}_ct")).map(|c| format!("{c:+6.2}")).unwrap_or_else(|| "     -".into());
        println!("  {base:<28} {v:8.1}  {full:8.1}  {cov}  {pk:7.1}  {} / {}", j("1"), j("2"));
    }
}

#[test]
#[ignore]
fn mesure_qualite() {
    let m = super::sans_denormaux(mesures);
    resume(&m);
    let out = std::env::var("ACAFLY_MESURE").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/target/qualite/mesure.json").into());
    if let Some(d) = std::path::Path::new(&out).parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(&out, serde_json::to_string_pretty(&m).unwrap()).unwrap();
    println!("\nMesure écrite : {out} ({} valeurs)", m.len());
    if let Ok(rp) = std::env::var("ACAFLY_REF") {
        let txt = std::fs::read_to_string(&rp).expect("ACAFLY_REF illisible");
        let r: BTreeMap<String, f64> = serde_json::from_str(&txt).expect("ACAFLY_REF invalide");
        println!("\n=== Écarts par rapport à {rp} (|delta| > 0,05) ===");
        let mut n = 0;
        for (k, v) in &m {
            match r.get(k) {
                Some(o) if (v - o).abs() > 0.05 => {
                    println!("  {k:<44} {o:10.3} -> {v:10.3}  ({:+.3})", v - o);
                    n += 1;
                }
                None => println!("  {k:<44} (nouveau) {v:10.3}"),
                _ => {}
            }
        }
        println!("  {n} écart(s)");
    }
}

#[test]
#[ignore]
fn bench_cpu() {
    super::sans_denormaux(bench_cpu_ftz)
}

fn bench_cpu_ftz() {
    let block = 128usize;
    let secs = 4.0f64;
    let frames = (secs * SR as f64) as usize;
    let notes = [48u8, 52, 55, 59, 62, 64, 67, 71];
    let mut rows = Vec::new();
    let mut cases: Vec<Patch> = factory_presets();
    let mut lourd = patch_scie();
    lourd.name = "Scie unisson 16".into();
    lourd.set("A.uni", 16.0);
    lourd.set("filt1.on", 1.0);
    let mut fm = lourd.clone();
    fm.name = "Scie uni 16 + FM par B".into();
    fm.set("A.warp1", 13.0);
    fm.set("A.warp1amt", 0.4);
    fm.set("B.on", 1.0);
    let mut lad = patch_scie();
    lad.name = "Scie + Ladder LP 24".into();
    lad.set("filt1.on", 1.0);
    lad.set("filt1.type", 9.0);
    lad.set("filt1.res", 0.6);
    lad.set("filt1.cutoff", 3000.0);
    let mut lad0 = lad.clone();
    lad0.name = "Scie + Ladder LP 24 (sans ×2)".into();
    cases.push(lad);
    cases.push(lad0);
    cases.push(lourd);
    let mut smpp = patch_nu("Sine", 0.0);
    smpp.name = "Oscillateur Sample (+7)".into();
    smpp.samples[0] = Some(Arc::new(SampleData::new("scie".into(), scie_additive(256, 256 * 400), SR)));
    for (k, v) in [("A.type", 1.0), ("A.sroot", 53.0), ("A.sloop", 1.0), ("A.sls", 0.0), ("A.sle", 1.0)] {
        smpp.set(k, v);
    }
    cases.push(smpp);
    let mut fm0 = fm.clone();
    fm0.name = "Scie uni 16 + FM (sans ×2)".into();
    cases.push(fm);
    cases.push(fm0);
    for mut p in cases {
        p.set("voice.poly", 16.0);
        // meilleur de 3 passes : le temps machine varie d'environ ±25 % d'un lancement à l'autre
        let (mut el, mut moy) = (f64::MAX, 0.0);
        for _ in 0..3 {
            let mut s = Synth::new(SR, PreparedPatch::new(p.clone(), SR, true));
            s.set_oversample(!p.name.ends_with("(sans ×2)"));
            s.set_profil(profil_banc());
            for &n in &notes {
                s.note_on(n, 0.9);
            }
            let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
            let t = std::time::Instant::now();
            let (mut done, mut actives) = (0, 0usize);
            while done < frames {
                s.process(&mut l, &mut r);
                actives += s.active_voices();
                done += block;
            }
            el = el.min(t.elapsed().as_secs_f64());
            moy = actives as f64 / (frames / block) as f64;
        }
        let rt = secs / el; // facteur temps réel
        rows.push((p.name.clone(), rt, moy, (rt * moy) as u32));
    }
    // effet Distortion seul (stéréo) : Tube (×4 + ADAA), Fold (×4 + ADAA), Bitcrush (ancien ×2)
    for (nom, mode) in [("Distortion Tube", 0.0f32), ("Distortion Fold", 5.0), ("Distortion Bitcrush (ancien ×2)", 12.0)] {
        let mut pv: Vec<f32> = FxType::Distortion.params().iter().map(|d| d.def).collect();
        pv[0] = mode;
        pv[1] = 0.6;
        let ctx = FxCtx { sr: SR, bpm: 120.0, dist_x8: profil_banc().dist_x8 };
        let mut el = f64::MAX;
        for _ in 0..3 {
            let mut fx = make(FxType::Distortion, SR);
            let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
            let t = std::time::Instant::now();
            let mut done = 0;
            let mut ph = 0.0f32;
            while done < frames {
                for k in 0..block {
                    ph = (ph + 220.0 / SR).fract();
                    l[k] = (ph * std::f32::consts::TAU).sin() * 0.5;
                    r[k] = l[k];
                }
                fx.process(&pv, &mut l, &mut r, &ctx);
                done += block;
            }
            el = el.min(t.elapsed().as_secs_f64());
        }
        let rt = secs / el;
        rows.push((nom.into(), rt, 1.0, rt as u32));
    }

    // sampler du séquenceur : 16 voix tenues (+7), stéréo, live / export
    {
        let mut l = scie_additive(256, 256 * 400);
        l.extend_from_slice(&[0.0; 3]);
        let smp = StereoSample::new("scie".into(), l.clone(), l, SR);
        let set = SamplerSettings { root: 60, level: 0.1, start: 0.0, end: 1.0, looped: true, loop_start: 0.0, attack: 0.001, sustain: 1.0, ..Default::default() };
        for (nom, taps) in [("Sampler 16 voix (live)", profil_banc().taps), ("Sampler 16 voix (export)", TAPS_EXPORT)] {
            let mut el = f64::MAX;
            for _ in 0..3 {
                let mut st = SamplerState::default();
                for k in 0..16u8 {
                    st.note_on(&set, &smp, SR, 61 + k, 0.9);
                }
                let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
                let t = std::time::Instant::now();
                let mut done = 0;
                while done < frames {
                    st.process(&set, Some(&smp), SR, taps, &mut l, &mut r);
                    done += block;
                }
                el = el.min(t.elapsed().as_secs_f64());
            }
            let rt = secs / el;
            rows.push((nom.into(), rt, 16.0, (rt * 16.0) as u32));
        }
    }
    rows.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
    println!("\nProfil : {:?}", profil_banc());
    println!("\n=== CPU (8 notes tenues, 48 kHz, buffer {block}) : facteur temps réel | voix actives moy. | voix tenables (1 cœur) ===");
    for (n, rt, moy, v) in &rows {
        let note = if *moy < 7.5 { "  (voix qui s'éteignent / mono : estimation peu fiable)" } else { "" };
        println!("  {n:<28} {rt:8.1}x  {moy:5.1}  ~{v} voix{note}");
    }
}

/// Départ des notes : saut du premier échantillon (rapport à la crête) et excès d'aigus
/// (> 5 kHz) des 1024 premiers échantillons par rapport à la partie tenue.
/// `cargo test --release clic_de_depart -- --ignored --nocapture`
/// Bibliothèque : `ACAFLY_LIB` (défaut : Musique\acaFly Studio\Library).
#[test]
#[ignore]
fn clic_de_depart() {
    super::sans_denormaux(clic_de_depart_ftz)
}

fn hf_part_db(x: &[f32]) -> f64 {
    let n = x.len();
    let mut b: Vec<Complex32> = (0..n)
        .map(|i| {
            let w = 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos();
            Complex32::new((x[i] as f64 * w) as f32, 0.0)
        })
        .collect();
    FftPlanner::<f32>::new().plan_fft_forward(n).process(&mut b);
    let k5 = (5000.0 / SR as f64 * n as f64) as usize;
    let tot: f64 = b[..n / 2].iter().map(|c| c.norm_sqr() as f64).sum();
    let hf: f64 = b[k5..n / 2].iter().map(|c| c.norm_sqr() as f64).sum();
    10.0 * (hf / tot.max(1e-30)).max(1e-30).log10()
}

fn clic_de_depart_ftz() {
    let mut cas: Vec<(String, Patch)> = factory_presets().into_iter().map(|p| (format!("usine/{}", p.name), p)).collect();
    let lib = std::env::var("ACAFLY_LIB").unwrap_or_else(|_| {
        let home = std::env::var("USERPROFILE").unwrap_or_default();
        format!("{home}\\Music\\acaFly Studio\\Library")
    });
    if let Ok(rd) = std::fs::read_dir(&lib) {
        let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for d in dirs {
            if let Ok((p, _)) = Patch::load(&d.join("preset.json")) {
                cas.push((format!("biblio/{}", d.file_name().unwrap().to_string_lossy()), p));
            }
        }
    }
    println!("\n=== Départ des notes (note 48) : saut initial / crête, excès d'aigus au départ ===");
    let mut nb = 0;
    for (nom, p) in &cas {
        let (l, _) = render_note(p, SR, 48, 1.0, 0.5, 0.5, 120.0);
        if l.len() < 20000 {
            continue;
        }
        let pk = l.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-9);
        let saut = l[..4].iter().fold(0.0f32, |m, v| m.max(v.abs())) / pk;
        let exces = hf_part_db(&l[..1024]) - hf_part_db(&l[12000..13024]);
        if saut > 0.05 || exces > 10.0 {
            nb += 1;
            println!("  {nom:<48} saut {:5.1} %   aigus au départ {:+6.1} dB", saut * 100.0, exces);
        }
    }
    println!("  {nb} son(s) sur {} avec un départ abrupt", cas.len());
}

/// Diagnostic : raies hors harmoniques du cas « paliers wtpos ».
#[test]
#[ignore]
fn diag_wtpos() {
    super::sans_denormaux(|| {
        let n = 60u8;
        let f0 = note_hz(n as f64 + DESACCORD_CT / 100.0) / 8.0;
        let mut p = patch_scie();
        p.set("A.wtpos", 0.5);
        p.set("lfo1.sync", 0.0);
        p.set("lfo1.rate", f0 as f32);
        p.set("lfo1.shape", 0.0);
        p.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(pid("A.wtpos")), amt: 0.15, bipolar: true, aux: None, curve: 0.0, bypass: false });
        let x = tenue(&p, n);
        let ps = power_spectrum(&x);
        let df = SR as f64 / N as f64;
        let tot: f64 = ps.iter().sum();
        let mut v: Vec<(f64, f64)> = Vec::new();
        for b in 1..ps.len() - 1 {
            let f = b as f64 * df;
            let h = f / f0;
            if f < 20000.0 && (h - h.round()).abs() * f0 > (TOL as f64 + 1.0) * df && ps[b] > ps[b - 1] && ps[b] >= ps[b + 1] {
                v.push((10.0 * (ps[b] / tot).log10(), f));
            }
        }
        v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
        for (db, f) in v.iter().take(15) {
            println!("  {f:9.2} Hz  ({:7.3} × f0/8)  {db:6.1} dB", f / f0);
        }
    })
}

/// Temps de rendu des sons de la bibliothèque (note 48, 1 s tenue, queue ≤ 10 s, 48 kHz) :
/// profil Export (rendu réel) et, pour comparaison, Maximale.
/// `cargo test --release temps_rendu_bibliotheque -- --ignored --nocapture`
#[test]
#[ignore]
fn temps_rendu_bibliotheque() {
    super::sans_denormaux(|| {
        let lib = std::path::Path::new(r"C:\Users\Fay\Music\acaFly Studio\Library");
        let mut v: Vec<_> = std::fs::read_dir(lib).unwrap().flatten().map(|e| e.path()).collect();
        v.sort();
        let (mut t_exp, mut t_max, mut n, mut dur) = (0.0f64, 0.0f64, 0, 0.0f64);
        for d in &v {
            let Ok((p, _)) = Patch::load(&d.join("preset.json")) else { continue };
            let t = std::time::Instant::now();
            let (l, _) = render_note(&p, SR, 48, 0.9, 1.0, 10.0, 120.0);
            t_exp += t.elapsed().as_secs_f64();
            let len = l.len();
            dur += len as f64 / SR as f64;
            let mut s = Synth::new(SR, PreparedPatch::new(p.clone(), SR, true));
            s.set_profil(super::Profil::MAXIMALE);
            s.note_on(48, 0.9);
            let (mut bl, mut br) = (vec![0.0f32; 256], vec![0.0f32; 256]);
            let t = std::time::Instant::now();
            let mut done = 0;
            while done < len {
                if done >= SR as usize {
                    s.note_off(48);
                }
                s.process(&mut bl, &mut br);
                done += 256;
            }
            t_max += t.elapsed().as_secs_f64();
            n += 1;
        }
        println!("{n} sons, {dur:.0} s d'audio : Export {t_exp:.1} s, Maximale {t_max:.1} s");
    })
}

/// Étape 9a : origine du résidu de `paliers_wtpos` (variantes, repli 20 kHz).
/// `cargo test --release diag_wtpos_9a -- --ignored --nocapture`
#[test]
#[ignore]
fn diag_wtpos_9a() {
    super::sans_denormaux(|| {
        let n = 60u8;
        let f0n = note_hz(n as f64 + DESACCORD_CT / 100.0);
        // (nom, smooth, pos centrale, profondeur, diviseur LFO)
        let cas: [(&str, f32, f32, f32, f64); 9] = [
            ("statique pos 0.5, smooth off", 0.0, 0.5, 0.0, 8.0),
            ("statique pos 0.5, smooth on", 1.0, 0.5, 0.0, 8.0),
            ("statique frame 1 pure", 1.0, 1.0 / 3.0, 0.0, 8.0),
            ("LFO f0/8 ±0.15, smooth off (banc)", 0.0, 0.5, 0.15, 8.0),
            ("LFO f0/8 ±0.15, smooth on", 1.0, 0.5, 0.15, 8.0),
            ("LFO f0/8 ±0.05 sans changer de frame, smooth off", 0.0, 1.0 / 3.0, 0.05, 8.0),
            ("LFO f0/16 ±0.15, smooth on", 1.0, 0.5, 0.15, 16.0),
            ("LFO f0/4 ±0.15, smooth on", 1.0, 0.5, 0.15, 4.0),
            ("LFO f0/8 ±0.15 traversant 3 frames, smooth on", 1.0, 0.5, 0.4, 8.0),
        ];
        for (nom, smooth, pos, amt, div) in cas {
            let f0 = f0n / div;
            let mut p = patch_scie();
            p.set("A.smooth", smooth);
            p.set("A.wtpos", pos);
            if amt > 0.0 {
                p.set("lfo1.sync", 0.0);
                p.set("lfo1.rate", f0 as f32);
                p.set("lfo1.shape", 0.0);
                p.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(pid("A.wtpos")), amt, bipolar: true, aux: None, curve: 0.0, bypass: false });
            }
            let a = analyse(&tenue(&p, n), f0, false);
            println!("  {nom:<52} repli 20k {:7.1} dB", a.alias_20k);
        }
    })
}

#[test]
fn analyse_scie_ideale() {
    // scie additive bornée à 20 kHz : pas d'aliasing, toutes les harmoniques présentes
    let x = scie_additive(256, N);
    let a = analyse(&x, SR as f64 / 256.0, true);
    assert!(a.alias_20k < -90.0, "{a:?}");
    assert!(a.harm_presentes > 0.99, "{a:?}");
    assert!(a.couverture_db.abs() < 0.2, "{a:?}");
}

#[test]
fn analyse_detecte_aliasing() {
    // scie naïve (non bornée) à 3 kHz : repliement nettement mesuré
    let f0 = 3000.0 * 1.0137;
    let x: Vec<f32> = (0..N).map(|i| ((i as f64 * f0 / SR as f64).fract() * 2.0 - 1.0) as f32).collect();
    let a = analyse(&x, f0, true);
    assert!(a.alias_20k > -40.0, "{a:?}");
}

/// Capture bit à bit du rendu direct (contrôle de non-régression d'un refactor) :
/// `ACAFLY_GOLDEN=dossier cargo test --release golden_dump -- --ignored`
/// Un fichier .f32 par preset (bibliothèque + usine) et un export de la démo.
#[test]
#[ignore]
fn golden_dump() {
    let out = std::path::PathBuf::from(std::env::var("ACAFLY_GOLDEN").expect("ACAFLY_GOLDEN"));
    std::fs::create_dir_all(&out).unwrap();
    let mut patches: Vec<(String, Patch)> = factory_presets().into_iter().enumerate().map(|(i, p)| (format!("usine{i:02}"), p)).collect();
    let lib = std::path::Path::new(r"C:\Users\Fay\Music\acaFly Studio\Library");
    if let Ok(rd) = std::fs::read_dir(lib) {
        let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        v.sort();
        for (i, d) in v.iter().enumerate() {
            if let Ok((p, _)) = Patch::load(&d.join("preset.json")) {
                patches.push((format!("lib{i:02}"), p));
            }
        }
    }
    for (nom, p) in &patches {
        super::sans_denormaux(|| {
            let mut s = Synth::new(SR, PreparedPatch::new(p.clone(), SR, true));
            s.set_bpm(120.0);
            let (mut l, mut r) = (vec![0.0f32; 100], vec![0.0f32; 100]);
            let mut buf: Vec<u8> = Vec::new();
            let total = (1.5 * SR) as usize;
            let mut t = 0usize;
            s.note_on(48, 0.9);
            while t < total {
                if t == (0.3 * SR) as usize / 100 * 100 {
                    s.note_on(60, 0.7);
                }
                if t == (1.0 * SR) as usize / 100 * 100 {
                    s.note_off(48);
                    s.note_off(60);
                }
                s.process(&mut l, &mut r);
                for k in 0..100 {
                    buf.extend_from_slice(&l[k].to_le_bytes());
                    buf.extend_from_slice(&r[k].to_le_bytes());
                }
                t += 100;
            }
            std::fs::write(out.join(format!("{nom}.f32")), &buf).unwrap();
        });
    }
    let p = crate::seq::model::Project::demo();
    let opt = crate::export::ExportOptions {
        range: crate::export::Range::Scene(0, 1),
        sr: 48000,
        depth: crate::wav::Depth::F32,
        tail: true,
        normalize: false,
        stems: false,
        stems_bus: false,
        path: out.join("demo.wav"),
    };
    crate::export::run(&p, &opt, &std::sync::atomic::AtomicU32::new(0), &std::sync::atomic::AtomicBool::new(false)).unwrap();
    println!("{} presets", patches.len());
}
