//! Moteur Forge : voix, oscillateurs (wavetable/sample, warps, unison), sub, bruit,
//! 2 filtres, enveloppes, LFO, matrice de modulation, rack d'effets.
//!
//! Le rendu se fait par blocs internes de `cb` échantillons (profil de qualité : 1 à
//! l'export, 4 ou 8 en direct), indépendamment de la taille des buffers de l'appelant.

use super::filter::{fast_tanh, Filter};
use super::fx::{FxCtx, FxRack};
use super::modulators::{Env, EnvParams, Lfo, LfoParams};
use super::patch::{ModDst, ModRow, Patch, SampleData};
use super::halfband::IirOs4;
use super::master::DcBlock;
use super::oversample::Decim2;
use super::resample;
use super::wavetable::Wavetable;
use crate::params::{self, ModSrc, IX, NUM_ENV, NUM_LFO, NUM_MACRO, NUM_SRC_SLOTS, PARAMS, SYNC_DIVS};

/// Taille maximale d'un bloc interne (profil Économe).
pub const CB_MAX: usize = 8;
/// Durée du fondu de l'option « anti-clic au départ » (s).
const ANTI_CLIC_S: f32 = 0.0003;
/// Constante de temps du glissement d'un potentiomètre (s) : ≈ 10 ms pour 95 %.
const GLISSEMENT_S: f32 = 0.0033;
/// Au-delà de ce nombre de réglages changés d'un coup : changement de preset, pas de glissement.
const MAX_GLISSEMENTS: usize = 6;
/// Bloc à 2× (sources suréchantillonnées).
const CB2: usize = 2 * CB_MAX;
/// Choix du niveau de mip en mode ×2 : false = comme à 1× (toute la marge sert contre le
/// repli des warps), true = à la fréquence 2× (plus d'aigus, plus d'étalement).
const OS_NIVEAU_2X: bool = false;
const MAX_UNI: usize = 16;
const MAX_VOICES: usize = 32;
const STEAL_FADE: f32 = 0.002; // s

/// Patch préparé côté interface (aucune allocation côté audio).
pub struct PreparedPatch {
    pub patch: Patch,
    pub base_norm: Vec<f32>,
    /// (index paramètre, lignes de modulation)
    pub param_mods: Vec<(usize, Vec<ModRow>)>,
    /// (index slot dans le rack, index param, lignes)
    pub fx_mods: Vec<(usize, usize, Vec<ModRow>)>,
    /// Nouveau rack si la structure des effets a changé
    pub rack: Option<FxRack>,
}

impl PreparedPatch {
    pub fn new(patch: Patch, sr: f32, rebuild_rack: bool) -> Box<PreparedPatch> {
        let base_norm = PARAMS.iter().zip(&patch.p).map(|(d, v)| d.value_to_norm(*v)).collect();
        let mut param_mods: Vec<(usize, Vec<ModRow>)> = Vec::new();
        let mut fx_mods: Vec<(usize, usize, Vec<ModRow>)> = Vec::new();
        for m in patch.mods.iter().filter(|m| !m.bypass && m.amt != 0.0) {
            match &m.dst {
                ModDst::Param(i) => match param_mods.iter_mut().find(|(j, _)| j == i) {
                    Some((_, v)) => v.push(m.clone()),
                    None => param_mods.push((*i, vec![m.clone()])),
                },
                ModDst::Fx { slot, param } => {
                    if !m.src.is_global() {
                        continue;
                    }
                    if let Some(si) = patch.fx.iter().position(|f| f.id == *slot) {
                        match fx_mods.iter_mut().find(|(a, b, _)| *a == si && b == param) {
                            Some((_, _, v)) => v.push(m.clone()),
                            None => fx_mods.push((si, *param, vec![m.clone()])),
                        }
                    }
                }
            }
        }
        let rack = if rebuild_rack { Some(FxRack::new(&patch.fx, sr)) } else { None };
        Box::new(PreparedPatch { patch, base_norm, param_mods, fx_mods, rack })
    }
}

#[derive(Clone, Copy)]
struct OscState {
    phases: [f64; MAX_UNI],
    spos: f64,
    sdir: f64,
    /// la boucle du sample a déjà été parcourue (repli du noyau des deux côtés)
    slooped: bool,
    /// Smooth coupé : position de frame de l'échantillon précédent (< 0 : début de note)
    wt_fp: f32,
    /// changement de frame en cours : de, vers, temps écoulé depuis le passage (échantillons),
    /// étape (0 = aucun, 1 à 4 = les quatre échantillons du saut adouci)
    wt_from: usize,
    wt_to: usize,
    wt_d: f32,
    wt_k: u8,
}

#[derive(Clone)]
struct NoiseState {
    pink: [[f32; 7]; 2],
    brown: [f32; 2],
    hold: [f32; 2],
    hold_ph: f32,
    prev: [f32; 2],
}

struct Voice {
    active: bool,
    note: u8,
    vel: f32,
    gate: bool,
    age: u64,
    pitch: f32,
    target_pitch: f32,
    envs: [Env; NUM_ENV],
    env_buf: [[f32; CB_MAX]; NUM_ENV],
    lfos: [Lfo; NUM_LFO],
    rand: f32,
    osc: [OscState; 3],
    sub_phase: f64,
    noise: NoiseState,
    filt: [[Filter; 2]; 2],
    /// ×4 des filtres de voix (Ladder/Diode, ou drive), par filtre et par canal
    fos: [[IirOs4; 2]; 2],
    /// facteur de suréchantillonnage de chaque filtre (1, 2 ou 4)
    fos_on: [usize; 2],
    vals: Vec<f32>,
    /// valeurs modulées du bloc précédent (rampe linéaire d'un bloc à l'autre)
    vals_prev: Vec<f32>,
    /// début de note : pas de rampe depuis des valeurs périmées
    mod_fresh: bool,
    src: [f32; NUM_SRC_SLOTS],
    last: [f32; 5], // A, B, C, sub, bruit (mono, échantillon précédent)
    /// décimateurs ×2 des 6 canaux du bus (mode suréchantillonné)
    dec: [Decim2; 6],
    /// canaux dont le décimateur contient encore du signal (à vider)
    dec_live: [bool; 6],
    os_on: bool,
    /// retrait du continu de la voix (avant l'enveloppe d'ampli), G/D
    dcb: [DcBlock; 2],
    /// échantillons écoulés depuis le départ de la note (fondu anti-clic)
    t_start: u32,
    fade: f32,      // 1 = normal ; décroît vers 0 lors d'un vol de voix
    fading: bool,
    pending: Option<(u8, f32)>,
    rng: u32,
}

impl Voice {
    fn new(sr: f32, seed: u32, hb: IirOs4) -> Voice {
        Voice {
            active: false,
            note: 60,
            vel: 1.0,
            gate: false,
            age: 0,
            pitch: 60.0,
            target_pitch: 60.0,
            envs: [Env::default(); NUM_ENV],
            env_buf: [[0.0; CB_MAX]; NUM_ENV],
            lfos: std::array::from_fn(|i| Lfo::new(seed.wrapping_mul(31).wrapping_add(i as u32 * 7919))),
            rand: 0.0,
            osc: [OscState { phases: [0.0; MAX_UNI], spos: 0.0, sdir: 1.0, slooped: false, wt_fp: -1.0, wt_from: 0, wt_to: 0, wt_d: 0.0, wt_k: 0 }; 3],
            sub_phase: 0.0,
            noise: NoiseState { pink: [[0.0; 7]; 2], brown: [0.0; 2], hold: [0.0; 2], hold_ph: 0.0, prev: [0.0; 2] },
            filt: std::array::from_fn(|_| [Filter::new(sr), Filter::new(sr)]),
            fos: [[hb; 2]; 2],
            fos_on: [1; 2],
            vals: PARAMS.iter().map(|d| d.def).collect(),
            vals_prev: PARAMS.iter().map(|d| d.def).collect(),
            mod_fresh: true,
            src: [0.0; NUM_SRC_SLOTS],
            last: [0.0; 5],
            dec: std::array::from_fn(|_| Decim2::default()),
            dec_live: [false; 6],
            os_on: false,
            dcb: [DcBlock::new(sr); 2],
            t_start: u32::MAX,
            fade: 1.0,
            fading: false,
            pending: None,
            rng: seed | 1,
        }
    }
    #[inline]
    fn rnd(&mut self) -> f32 {
        xrnd(&mut self.rng)
    }
    fn reset_filters(&mut self) {
        for d in self.dcb.iter_mut() {
            d.reset();
        }
        for row in self.filt.iter_mut() {
            for f in row.iter_mut() {
                f.reset();
            }
        }
        for row in self.fos.iter_mut() {
            for o in row.iter_mut() {
                o.reset();
            }
        }
    }

    fn reset_dec(&mut self) {
        for d in self.dec.iter_mut() {
            d.reset();
        }
        self.dec_live = [false; 6];
    }
    /// Remise à zéro sans allocation (thread audio).
    fn clear(&mut self, seed: u32) {
        self.active = false;
        self.gate = false;
        self.age = 0;
        self.envs = [Env::default(); NUM_ENV];
        self.lfos = std::array::from_fn(|i| Lfo::new(seed.wrapping_mul(31).wrapping_add(i as u32 * 7919)));
        self.reset_filters();
        self.noise = NoiseState { pink: [[0.0; 7]; 2], brown: [0.0; 2], hold: [0.0; 2], hold_ph: 0.0, prev: [0.0; 2] };
        self.last = [0.0; 5];
        self.reset_dec();
        self.fade = 1.0;
        self.fading = false;
        self.pending = None;
        self.rng = seed | 1;
    }
}

#[inline]
fn xrnd(s: &mut u32) -> f32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s as f32 / u32::MAX as f32
}

pub struct Synth {
    sr: f32,
    pp: Box<PreparedPatch>,
    rack: FxRack,
    voices: Vec<Voice>,
    age: u64,
    held: Vec<u8>,
    sustain_notes: Vec<u8>,
    free_lfos: [Lfo; NUM_LFO],
    free_vals: [f32; NUM_LFO],
    bpm: f32,
    mw: f32,
    pb: f32,
    /// pitch bend du bloc précédent (rampe)
    pb_prev: f32,
    /// réglages continus en cours de glissement (potentiomètre tourné) : cible de chacun
    p_target: Vec<f32>,
    /// réglages du bloc précédent (rampe des réglages non modulés)
    p_prev: Vec<f32>,
    /// indices en mouvement (capacité réservée : pas d'allocation côté audio)
    moving: Vec<usize>,
    /// macros effectives lissées (automation du séquenceur)
    macro_cur: [f32; NUM_MACRO],
    macro_init: bool,
    at: f32,
    macro_override: [Option<f32>; NUM_MACRO],
    out_l: [f32; CB_MAX],
    out_r: [f32; CB_MAX],
    pos: usize,
    // tampons de travail
    bus: [[f32; CB_MAX]; 6], // F1 L/R, F2 L/R, direct L/R
    /// suréchantillonnage ×2 des sources quand un warp est actif
    oversample: bool,
    /// points du noyau sinc de l'oscillateur Sample (profil de qualité)
    sinc_taps: usize,
    /// taille du bloc interne en cours, et celle à prendre au prochain bloc
    cb: usize,
    cb_next: usize,
    /// filtres qui saturent : ×4 (sinon ×2)
    filt_x4: bool,
    /// Distortion du rack : ×8 (sinon ×4)
    dist_x8: bool,
    /// saturation après le synthé (Distortion en insert de piste) : pas de marge d'harmoniques
    ext_nl: bool,
    pub peak: f32,
}

#[inline]
fn pan_gains(p: f32) -> (f32, f32) {
    let a = (p.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2)
}

#[inline]
fn src_value(src: &[f32; NUM_SRC_SLOTS], s: ModSrc, bipolar: bool, curve: f32) -> f32 {
    let mut v = src[s.slot()];
    if curve != 0.0 {
        let e = (2.0f32).powf(curve * 3.0);
        v = if v >= 0.0 { v.powf(e) } else { -(-v).powf(e) };
    }
    if bipolar && !matches!(s, ModSrc::PitchBend | ModSrc::Note) { v * 2.0 - 1.0 } else { v }
}

#[inline]
fn warp(ph: f32, mode: usize, amt: f32, m: &[f32; 5]) -> (f32, f32) {
    if amt <= 0.0 && mode != 0 {
        return (ph, 1.0);
    }
    match mode {
        1 => ((ph * (1.0 + amt * 7.0)).fract(), 1.0),
        2 => (1.0 - (1.0 - ph).powf(1.0 + amt * 4.0), 1.0),
        3 => (ph.powf(1.0 + amt * 4.0), 1.0),
        4 => {
            let e = 1.0 + amt * 4.0;
            if ph < 0.5 { (0.5 * (1.0 - (1.0 - 2.0 * ph).powf(e)), 1.0) } else { (0.5 + 0.5 * (2.0 * ph - 1.0).powf(e), 1.0) }
        }
        5 => {
            let w = 1.0 - amt * 0.95;
            if ph < w { (ph / w, 1.0) } else { (0.0, 0.0) }
        }
        6 | 7 => {
            let w = if mode == 6 { 0.5 + amt * 0.45 } else { 0.5 - amt * 0.45 };
            if ph < w { (ph / w * 0.5, 1.0) } else { (0.5 + (ph - w) / (1.0 - w) * 0.5, 1.0) }
        }
        8 => (ph, if ph > 1.0 - amt { -1.0 } else { 1.0 }),
        9 => {
            let mir = if ph < 0.5 { 2.0 * ph } else { 2.0 - 2.0 * ph } * 0.5;
            (ph + (mir - ph) * amt, 1.0)
        }
        10 => {
            let n = 4.0 + (1.0 - amt) * (1.0 - amt) * 500.0;
            ((ph * n).floor() / n, 1.0)
        }
        11 => ((ph + amt * (2.0 * std::f32::consts::PI * ph).sin() / (2.0 * std::f32::consts::PI)).rem_euclid(1.0), 1.0),
        12 => {
            let d = 0.5 - amt * 0.49;
            if ph < d { (ph * 0.5 / d, 1.0) } else { (0.5 + (ph - d) * 0.5 / (1.0 - d), 1.0) }
        }
        13 => ((ph + amt * 2.0 * m[1]).rem_euclid(1.0), 1.0),
        14 => ((ph + amt * 2.0 * m[2]).rem_euclid(1.0), 1.0),
        15 => ((ph + amt * 2.0 * m[0]).rem_euclid(1.0), 1.0),
        16 => ((ph + amt * 2.0 * m[3]).rem_euclid(1.0), 1.0),
        17 => ((ph + amt * 2.0 * m[4]).rem_euclid(1.0), 1.0),
        18 => ((ph + amt * 0.5 * m[1]).rem_euclid(1.0), 1.0),
        19 => (ph, 1.0 - amt + amt * (0.5 + 0.5 * m[1])),
        20 => (ph, 1.0 + (m[1] - 1.0) * amt),
        21 => (ph, 1.0 + (m[2] - 1.0) * amt),
        _ => (ph, 1.0),
    }
}

/// Correction polyBLEP des sauts créés par les warps Sync (1), PWM (5) et Flip (8).
/// `ph` : phase maîtresse (avant warp), `dt` : incrément de phase. Chaque saut, au bord `e`
/// de la phase, vaut `après − avant` lu sur la table au même niveau de mip ; la correction
/// (saut/2 · polyBLEP) n'est calculée qu'à moins d'un échantillon du bord.
#[inline]
fn warp_blep(t: &Wavetable, ph: f32, dt: f32, mode: usize, amt: f32, pos: f32, lv: (usize, f32), smooth: bool) -> f32 {
    let near = |e: f32| {
        let d = (ph - e).rem_euclid(1.0);
        if d < dt || d > 1.0 - dt { Some(d) } else { None }
    };
    let rd = |x: f32| t.read_mix(x, pos, lv.0, lv.1, smooth);
    let mut c = 0.0;
    match mode {
        1 => {
            // sync : au retour de la phase maîtresse, table(frac(r)) -> table(0)
            if let Some(d) = near(0.0) {
                let r = 1.0 + amt * 7.0;
                c += 0.5 * (rd(0.0) - rd(r.fract())) * poly_blep(d, dt);
            }
        }
        5 => {
            // PWM : fin de fenêtre (table(1-) = table(0) -> 0), puis retour (0 -> table(0))
            let w = 1.0 - amt * 0.95;
            let (nw, n0) = (near(w), near(0.0));
            if nw.is_some() || n0.is_some() {
                let v0 = rd(0.0);
                if let Some(d) = nw {
                    c -= 0.5 * v0 * poly_blep(d, dt);
                }
                if let Some(d) = n0 {
                    c += 0.5 * v0 * poly_blep(d, dt);
                }
            }
        }
        8 => {
            // flip : signe inversé sur [1 − amt, 1) : +v(e) -> −v(e), puis −v(0) -> +v(0)
            let e = 1.0 - amt;
            if let Some(d) = near(e) {
                c -= rd(e) * poly_blep(d, dt);
            }
            if let Some(d) = near(0.0) {
                c += rd(0.0) * poly_blep(d, dt);
            }
        }
        _ => {}
    }
    c
}

/// Facteur d'élargissement spectral d'un warp (choix du mipmap).
#[inline]
fn warp_bw(mode: usize, amt: f32) -> f32 {
    match mode {
        1 => 1.0 + amt * 7.0,
        2..=7 | 12 => 1.0 + amt * 3.0,
        13..=17 => 1.0 + amt * 6.0,
        10 => 2.0,
        _ => 1.0,
    }
}

/// Oscillateur (0 = A, 1 = B, 2 = C) lu par un warp de modulation, s'il y en a un.
#[inline]
fn warp_source_osc(mode: usize) -> Option<usize> {
    match mode {
        13 | 18 | 19 | 20 => Some(1),
        14 | 21 => Some(2),
        15 => Some(0),
        _ => None,
    }
}

/// Primitive de la B-spline cubique centrée (support [−2, 2]) : marche adoucie de 0 à 1.
#[inline]
fn bspline3_cdf(t: f32) -> f32 {
    let a = t.abs();
    let half = if a >= 2.0 {
        0.5
    } else if a >= 1.0 {
        let u = 2.0 - a;
        0.5 - u * u * u * u / 24.0
    } else {
        2.0 * a / 3.0 - a * a * a / 3.0 + a * a * a * a / 8.0
    };
    if t >= 0.0 { 0.5 + half } else { 0.5 - half }
}

/// Ajoute une source stéréo aux canaux du bus selon sa sortie (F1, F2, F1+F2, direct).
#[inline]
fn route_add<const N: usize>(bus: &mut [[f32; N]; 6], used: &mut [bool; 6], route: usize, l: &[f32], r: &[f32]) {
    let targets: &[usize] = match route {
        0 => &[0],
        1 => &[1],
        2 => &[0, 1],
        _ => &[2],
    };
    for &t in targets {
        used[t * 2] = true;
        used[t * 2 + 1] = true;
        for k in 0..l.len() {
            bus[t * 2][k] += l[k];
            bus[t * 2 + 1][k] += r[k];
        }
    }
}

/// Ordre de rendu de A/B/C : chacun après ses modulateurs ; en cas de boucle, ordre A, B, C.
fn osc_order(deps: &[[bool; 3]; 3]) -> [usize; 3] {
    let mut order = [0usize; 3];
    let mut done = [false; 3];
    for slot in order.iter_mut() {
        let ready = (0..3).find(|&o| !done[o] && (0..3).all(|j| j == o || !deps[o][j] || done[j]));
        let next = ready.unwrap_or_else(|| (0..3).find(|&o| !done[o]).unwrap());
        *slot = next;
        done[next] = true;
    }
    order
}

#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let t = t / dt;
        t + t - t * t - 1.0
    } else if t > 1.0 - dt {
        let t = (t - 1.0) / dt;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

impl Synth {
    pub fn new(sr: f32, pp: Box<PreparedPatch>) -> Synth {
        let mut pp = pp;
        let rack = pp.rack.take().unwrap_or_else(|| FxRack::new(&pp.patch.fx, sr));
        let p0 = pp.patch.p.clone();
        Synth {
            sr,
            rack,
            voices: {
                let hb = IirOs4::for_rate(sr, 90.0);
                (0..MAX_VOICES).map(|i| Voice::new(sr, 0x9E37_79B9u32.wrapping_mul(i as u32 + 1), hb)).collect()
            },
            pp,
            age: 0,
            held: Vec::with_capacity(128),
            sustain_notes: Vec::with_capacity(128),
            free_lfos: std::array::from_fn(|i| Lfo::new(1234 + i as u32)),
            free_vals: [0.0; NUM_LFO],
            bpm: 120.0,
            mw: 0.0,
            pb: 0.0,
            pb_prev: 0.0,
            p_target: p0.clone(),
            p_prev: p0,
            moving: Vec::with_capacity(PARAMS.len()),
            macro_cur: [0.0; NUM_MACRO],
            macro_init: false,
            at: 0.0,
            macro_override: [None; NUM_MACRO],
            out_l: [0.0; CB_MAX],
            out_r: [0.0; CB_MAX],
            pos: super::Profil::MAXIMALE.cb,
            bus: [[0.0; CB_MAX]; 6],
            oversample: true,
            sinc_taps: super::Profil::MAXIMALE.taps,
            cb: super::Profil::MAXIMALE.cb,
            cb_next: super::Profil::MAXIMALE.cb,
            filt_x4: super::Profil::MAXIMALE.filt_x4,
            dist_x8: super::Profil::MAXIMALE.dist_x8,
            ext_nl: false,
            peak: 0.0,
        }
    }

    /// Qualité de lecture des samples : points du noyau sinc (16, 32 ou 64).
    pub fn set_sinc_taps(&mut self, taps: usize) {
        self.sinc_taps = taps;
    }

    /// Profil de qualité (bloc de modulation, points sinc, ×4/×2 des filtres).
    /// Le bloc change à la frontière du bloc en cours.
    pub fn set_profil(&mut self, q: super::Profil) {
        self.sinc_taps = q.taps;
        self.cb_next = q.cb.clamp(1, CB_MAX);
        self.filt_x4 = q.filt_x4;
        self.dist_x8 = q.dist_x8;
    }

    /// Une saturation suit le synthé (Distortion en insert de piste).
    pub fn set_ext_nl(&mut self, on: bool) {
        self.ext_nl = on;
    }

    /// Active/désactive le suréchantillonnage ×2 des sources (warps). Défaut : actif.
    pub fn set_oversample(&mut self, on: bool) {
        self.oversample = on;
    }

    pub fn sample_rate(&self) -> f32 {
        self.sr
    }
    pub fn patch(&self) -> &Patch {
        &self.pp.patch
    }

    /// Remplace le patch ; renvoie l'ancien pour libération hors du thread audio.
    pub fn set_patch(&mut self, mut pp: Box<PreparedPatch>) -> Box<PreparedPatch> {
        // Réglages continus : le nouveau patch démarre à la valeur courante et glisse vers la
        // sienne (≈ 10 ms). Les choix discrets changent tout de suite. Si beaucoup de réglages
        // changent d'un coup (changement de preset), tout change tout de suite.
        {
            let old = &self.pp.patch.p;
            let is_moving = |i: usize, m: &[usize]| m.contains(&i);
            let nlen = pp.patch.p.len();
            let changed = (0..PARAMS.len().min(old.len()).min(nlen))
                .filter(|&i| !PARAMS[i].is_discrete() && old[i] != pp.patch.p[i] && !is_moving(i, &self.moving))
                .count();
            if changed > MAX_GLISSEMENTS || old.len() != nlen {
                self.moving.clear();
            } else {
                for i in 0..nlen {
                    if PARAMS[i].is_discrete() || old[i] == pp.patch.p[i] {
                        if !is_moving(i, &self.moving) {
                            continue;
                        }
                    }
                    self.p_target[i] = pp.patch.p[i];
                    pp.patch.p[i] = old[i];
                    pp.base_norm[i] = PARAMS[i].value_to_norm(old[i]);
                    if !is_moving(i, &self.moving) && self.moving.len() < self.moving.capacity() {
                        self.moving.push(i);
                    }
                }
            }
            self.p_prev.copy_from_slice(&pp.patch.p);
        }
        if let Some(r) = pp.rack.take() {
            let old = std::mem::replace(&mut self.rack, r);
            pp.rack = Some(old); // repart vers l'interface avec l'ancien patch
        } else {
            self.rack.update(&pp.patch.fx);
        }
        std::mem::replace(&mut self.pp, pp)
    }

    pub fn set_bpm(&mut self, bpm: f32) {
        self.bpm = bpm.max(1.0);
    }
    pub fn set_mod_wheel(&mut self, v: f32) {
        self.mw = v.clamp(0.0, 1.0);
    }
    pub fn set_pitch_bend(&mut self, v: f32) {
        self.pb = v.clamp(-1.0, 1.0);
    }
    pub fn set_aftertouch(&mut self, v: f32) {
        self.at = v.clamp(0.0, 1.0);
    }
    pub fn set_macro_override(&mut self, i: usize, v: Option<f32>) {
        if i < NUM_MACRO {
            self.macro_override[i] = v;
        }
    }

    /// Remet tout à zéro (début de lecture / export) : rendu reproductible.
    pub fn reset(&mut self) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            v.clear(0x9E37_79B9u32.wrapping_mul(i as u32 + 1));
        }
        self.free_lfos = std::array::from_fn(|i| Lfo::new(1234 + i as u32));
        self.held.clear();
        self.age = 0;
        self.cb = self.cb_next;
        self.pos = self.cb;
        self.rack.reset();
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    pub fn all_notes_off(&mut self) {
        self.held.clear();
        for v in self.voices.iter_mut() {
            if v.active {
                v.gate = false;
                for e in v.envs.iter_mut() {
                    e.release();
                }
            }
        }
    }

    pub fn panic(&mut self) {
        self.held.clear();
        for v in self.voices.iter_mut() {
            v.active = false;
            v.pending = None;
        }
        self.rack.reset();
    }

    fn start_voice(&mut self, vi: usize, note: u8, vel: f32, legato: bool) {
        let p = &self.pp.patch.p;
        let ix = &*IX;
        let porta = p[ix.porta];
        let glide_always = p[ix.porta_mode] < 0.5;
        self.age += 1;
        let age = self.age;
        let free_phases: [f32; NUM_LFO] = std::array::from_fn(|i| self.free_lfos[i].phase);
        let v = &mut self.voices[vi];
        let was_active = v.active && !v.fading;
        let prev_pitch = v.pitch;
        v.active = true;
        v.fading = false;
        v.fade = 1.0;
        v.note = note;
        v.vel = vel;
        v.gate = true;
        v.age = age;
        v.target_pitch = note as f32;
        let glide = porta > 0.0005 && was_active && (glide_always || legato);
        v.pitch = if glide { prev_pitch } else { note as f32 };
        if !(legato && was_active) {
            v.mod_fresh = true;
            v.t_start = 0;
            // voix silencieuse : retrait du continu repart de zéro (pas pendant un son tenu)
            if !was_active {
                for d in v.dcb.iter_mut() {
                    d.reset();
                }
            }
        }
        if legato && was_active {
            // legato : pas de redéclenchement, sauf enveloppes « retrig legato »
            for (i, e) in v.envs.iter_mut().enumerate() {
                if p[ix.env[i].legato_retrig] > 0.5 {
                    e.trigger(true);
                }
            }
            return;
        }
        v.rand = v.rnd();
        for e in v.envs.iter_mut() {
            e.trigger(false);
        }
        for i in 0..NUM_LFO {
            let mode = p[ix.lfo[i].mode] as usize;
            let ph = p[ix.lfo[i].phase];
            if mode == 1 {
                v.lfos[i].phase = free_phases[i];
            } else {
                v.lfos[i].trigger(0.0);
                let _ = ph;
            }
        }
        for o in 0..3 {
            let oi = &ix.osc[o];
            let phase = p[oi.phase];
            let rnd_amt = p[oi.rand];
            for u in 0..MAX_UNI {
                let r = v.rnd();
                v.osc[o].phases[u] = (phase + rnd_amt * r).fract() as f64;
            }
            let rev = p[oi.srev] > 0.5;
            let len = self.pp.patch.samples[o].as_ref().map(|s| s.data.len()).unwrap_or(0) as f64;
            v.osc[o].spos = if rev { p[oi.send] as f64 * len - 1.0 } else { p[oi.sstart] as f64 * len };
            v.osc[o].slooped = false;
            v.osc[o].sdir = if rev { -1.0 } else { 1.0 };
            v.osc[o].wt_fp = -1.0;
            v.osc[o].wt_k = 0;
        }
        v.sub_phase = 0.0;
        v.reset_filters();
        v.last = [0.0; 5];
        v.reset_dec();
    }

    pub fn note_on(&mut self, note: u8, vel: f32) {
        if vel <= 0.0 {
            self.note_off(note);
            return;
        }
        let p = &self.pp.patch.p;
        let ix = &*IX;
        let mono = p[ix.mono] > 0.5;
        let legato = p[ix.legato] > 0.5;
        let poly = (p[ix.poly] as usize).clamp(1, MAX_VOICES);
        self.held.retain(|&n| n != note);
        if self.held.len() < 128 {
            self.held.push(note);
        }
        if mono {
            // une seule voix (la 0)
            let held_before = self.held.len() > 1;
            let active = self.voices[0].active && !self.voices[0].fading;
            self.start_voice(0, note, vel, legato && held_before && active);
            return;
        }
        // même note déjà en cours : on la relance dans la même voix
        if let Some(vi) = self.voices[..poly].iter().position(|v| v.active && v.note == note && !v.fading) {
            self.steal(vi, note, vel);
            return;
        }
        if let Some(vi) = self.voices[..poly].iter().position(|v| !v.active) {
            self.start_voice(vi, note, vel, false);
            return;
        }
        // vol de voix : priorité aux voix relâchées, puis la plus ancienne
        let vi = (0..poly)
            .min_by_key(|&i| (self.voices[i].gate as u8, self.voices[i].age))
            .unwrap_or(0);
        self.steal(vi, note, vel);
    }

    fn steal(&mut self, vi: usize, note: u8, vel: f32) {
        let v = &mut self.voices[vi];
        if v.envs[0].level < 0.001 {
            self.start_voice(vi, note, vel, false);
        } else {
            v.fading = true;
            v.pending = Some((note, vel));
        }
    }

    pub fn note_off(&mut self, note: u8) {
        let p = &self.pp.patch.p;
        let ix = &*IX;
        let mono = p[ix.mono] > 0.5;
        let legato = p[ix.legato] > 0.5;
        self.held.retain(|&n| n != note);
        if mono {
            let v = &self.voices[0];
            if v.active && v.note == note {
                if let Some(&prev) = self.held.last() {
                    // retour à la note précédente encore tenue
                    let vel = v.vel;
                    self.start_voice(0, prev, vel, legato);
                } else {
                    let v = &mut self.voices[0];
                    v.gate = false;
                    for e in v.envs.iter_mut() {
                        e.release();
                    }
                }
            }
            return;
        }
        for v in self.voices.iter_mut() {
            if v.active && v.gate && v.note == note && !v.fading {
                v.gate = false;
                for e in v.envs.iter_mut() {
                    e.release();
                }
            }
            if v.fading {
                if let Some((n, _)) = v.pending {
                    if n == note {
                        v.pending = None;
                    }
                }
            }
        }
    }

    /// Remplit `l`/`r` (écrase). Taille quelconque.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        let mut i = 0;
        while i < n {
            if self.pos >= self.cb {
                self.cb = self.cb_next;
                self.render_block();
                self.pos = 0;
            }
            let take = (self.cb - self.pos).min(n - i);
            l[i..i + take].copy_from_slice(&self.out_l[self.pos..self.pos + take]);
            r[i..i + take].copy_from_slice(&self.out_r[self.pos..self.pos + take]);
            self.pos += take;
            i += take;
        }
    }

    fn render_block(&mut self) {
        let sr = self.sr;
        let cb = self.cb;
        let dt = 1.0 / sr;
        let dtb = cb as f32 * dt;
        let ix = &*IX;
        self.out_l = [0.0; CB_MAX];
        self.out_r = [0.0; CB_MAX];

        // LFO libres (globaux)
        {
            let p = &self.pp.patch.p;
            for i in 0..NUM_LFO {
                let li = &ix.lfo[i];
                if p[li.mode] as usize != 1 {
                    continue;
                }
                let hz = lfo_hz(p[li.rate], p[li.sync] as usize, self.bpm);
                let lp = LfoParams { hz, shape: p[li.shape] as usize, mode: 1, phase: p[li.phase], smooth: p[li.smooth], rise: 0.0, delay: 0.0, draw: &self.pp.patch.lfo_draw[i] };
                self.free_vals[i] = self.free_lfos[i].tick(&lp, dtb);
            }
        }

        // potentiomètres en mouvement : un pas par bloc (exponentiel, ≈ 10 ms à 95 %)
        let a_glis = 1.0 - (-dtb / GLISSEMENT_S).exp();
        let mut j = 0;
        while j < self.moving.len() {
            let i = self.moving[j];
            let pp = &mut *self.pp;
            self.p_prev[i] = pp.patch.p[i];
            let t = self.p_target[i];
            if pp.patch.p[i] == t {
                self.moving.swap_remove(j);
                continue;
            }
            let d = &PARAMS[i];
            let nt = d.value_to_norm(t);
            let mut n = pp.base_norm[i];
            n += (nt - n) * a_glis;
            if (nt - n).abs() < 1e-5 {
                pp.patch.p[i] = t;
                pp.base_norm[i] = nt;
            } else {
                pp.patch.p[i] = d.norm_to_value(n);
                pp.base_norm[i] = n;
            }
            j += 1;
        }

        let mut globals = [0.0f32; NUM_SRC_SLOTS];
        globals[ModSrc::ModWheel.slot()] = self.mw;
        globals[ModSrc::PitchBend.slot()] = self.pb;
        globals[ModSrc::Aftertouch.slot()] = self.at;
        // macros : valeur effective lissée (l'automation arrive par paliers de 64 échantillons)
        let a_mac = 1.0 - (-dtb / 0.004f32).exp();
        for m in 0..NUM_MACRO {
            let t = self.macro_override[m].unwrap_or(self.pp.patch.p[ix.macros[m]]);
            if !self.macro_init {
                self.macro_cur[m] = t;
            }
            let c = &mut self.macro_cur[m];
            *c += (t - *c) * a_mac;
            if (t - *c).abs() < 1e-6 {
                *c = t;
            }
            globals[ModSrc::Macro(m as u8).slot()] = *c;
        }
        self.macro_init = true;

        let nv = self.voices.len();
        for vi in 0..nv {
            if !self.voices[vi].active {
                continue;
            }
            self.render_voice(vi, &globals, dt, dtb);
            // fin de vol : démarre la note en attente
            if self.voices[vi].fading && self.voices[vi].fade <= 0.0 {
                self.voices[vi].active = false;
                self.voices[vi].fading = false;
                if let Some((n, v)) = self.voices[vi].pending.take() {
                    self.start_voice(vi, n, v, false);
                }
            }
        }

        self.pb_prev = self.pb;

        // Paramètres d'effets modulés par les sources globales
        for (si, pi, rows) in &self.pp.fx_mods {
            if let Some(slot) = self.pp.patch.fx.get(*si) {
                let d = &slot.kind.params()[*pi];
                let mut n = d.value_to_norm(slot.p[*pi]);
                for m in rows {
                    let mut s = src_value(&globals, m.src, m.bipolar, m.curve);
                    if let Some(a) = m.aux {
                        s *= globals[a.slot()];
                    }
                    n += m.amt * s;
                }
                self.rack.set_effective(*si, *pi, d.norm_to_value(n));
            }
        }

        let ctx = FxCtx { sr, bpm: self.bpm, dist_x8: self.dist_x8 };
        self.rack.process(&mut self.out_l[..cb], &mut self.out_r[..cb], &ctx);
        let vol = self.pp.patch.p[ix.master_vol];
        let g = vol * vol * 2.0; // courbe audio, 0.7 ≈ 0 dB
        let mut pk = 0.0f32;
        for k in 0..cb {
            self.out_l[k] *= g;
            self.out_r[k] *= g;
            pk = pk.max(self.out_l[k].abs()).max(self.out_r[k].abs());
        }
        self.peak = self.peak.max(pk);
    }

    fn render_voice(&mut self, vi: usize, globals: &[f32; NUM_SRC_SLOTS], dt: f32, dtb: f32) {
        let ix = &*IX;
        let pp = &self.pp;
        let patch = &pp.patch;
        let p = &patch.p;
        let bpm = self.bpm;
        let sr = self.sr;
        let free_vals = self.free_vals;
        let pb_prev = self.pb_prev;
        let p_prev = &self.p_prev;
        let os_enabled = self.oversample;
        let ext_nl = self.ext_nl;
        let cb = self.cb;
        let filt_fac: usize = if self.filt_x4 { 4 } else { 2 };
        let kern = resample::kernel(self.sinc_taps);
        let v = &mut self.voices[vi];

        // --- enveloppes (par échantillon) ---
        for e in 0..NUM_ENV {
            let ei = &ix.env[e];
            let ep = EnvParams {
                delay: p[ei.delay], attack: p[ei.attack], hold: p[ei.hold], decay: p[ei.decay], sustain: p[ei.sustain],
                release: p[ei.release], ac: p[ei.acurve], dc: p[ei.dcurve], rc: p[ei.rcurve],
            };
            for k in 0..cb {
                v.env_buf[e][k] = v.envs[e].tick(&ep, dt);
            }
        }
        // --- sources ---
        v.src = *globals;
        for e in 0..NUM_ENV {
            v.src[ModSrc::Env(e as u8).slot()] = v.env_buf[e][0];
        }
        for i in 0..NUM_LFO {
            let li = &ix.lfo[i];
            let mode = p[li.mode] as usize;
            let val = if mode == 1 {
                free_vals[i]
            } else {
                let hz = lfo_hz(p[li.rate], p[li.sync] as usize, bpm);
                let lp = LfoParams { hz, shape: p[li.shape] as usize, mode, phase: p[li.phase], smooth: p[li.smooth], rise: p[li.rise], delay: p[li.delay], draw: &patch.lfo_draw[i] };
                v.lfos[i].tick(&lp, dtb)
            };
            v.src[ModSrc::Lfo(i as u8).slot()] = val;
        }
        v.src[ModSrc::Vel.slot()] = v.vel;
        v.src[ModSrc::Note.slot()] = (v.note as f32 - 60.0) / 60.0;
        v.src[ModSrc::Rand.slot()] = v.rand;

        // --- valeurs modulées ---
        // (on ne recopie que les paramètres modulés ; les autres sont lus dans `p`)
        // Les valeurs sont prises en fin de bloc et rejointes par une rampe linéaire depuis celles
        // du bloc précédent (pas de paliers tous les 16 échantillons) ; retard : un bloc.
        let fresh = v.mod_fresh;
        v.mod_fresh = false;
        for (pi, rows) in &pp.param_mods {
            v.vals_prev[*pi] = v.vals[*pi];
            let mut n = pp.base_norm[*pi];
            for m in rows {
                let mut s = src_value(&v.src, m.src, m.bipolar, m.curve);
                if let Some(a) = m.aux {
                    s *= v.src[a.slot()];
                }
                n += m.amt * s;
            }
            v.vals[*pi] = PARAMS[*pi].norm_to_value(n);
            if fresh {
                v.vals_prev[*pi] = v.vals[*pi];
            }
        }
        let vals = &v.vals;
        let vals_prev = &v.vals_prev;
        let modded = |i: usize| -> bool { pp.param_mods.iter().any(|(j, _)| *j == i) };
        let val = |i: usize| -> f32 { if modded(i) { vals[i] } else { p[i] } };
        // valeur au début du bloc (fin du bloc précédent)
        let val0 = |i: usize| -> f32 { if modded(i) { vals_prev[i] } else { p_prev[i] } };

        // --- glide ---
        let vp0 = v.pitch;
        let porta = p[ix.porta];
        if porta > 0.0005 && (v.pitch - v.target_pitch).abs() > 0.001 {
            let a = 1.0 - (-dtb / (porta * 0.35)).exp();
            v.pitch += (v.target_pitch - v.pitch) * a;
        } else {
            v.pitch = v.target_pitch;
        }
        let bend = self.pb * p[ix.pb_range];
        let bend0 = pb_prev * p[ix.pb_range];
        let tune = p[ix.tune] / 100.0;

        for b in self.bus.iter_mut() {
            *b = [0.0; CB_MAX];
        }

        // --- suréchantillonnage ×2 des sources (oscillateurs + sub) quand un warp est actif ---
        // (déclenché par le mode du warp, pas par sa quantité : pas de saut de latence en cours de note)
        let os = os_enabled
            && (0..3).any(|o| {
                let oi = &ix.osc[o];
                p[oi.on] > 0.5 && p[oi.type_] as usize != 1 && (p[oi.warp1] as usize != 0 || p[oi.warp2] as usize != 0)
            });
        if os != v.os_on {
            for d in v.dec.iter_mut() {
                d.reset();
            }
            v.dec_live = [false; 6];
            v.os_on = os;
        }
        let fos: usize = if os { 2 } else { 1 };
        let n = cb * fos;
        // filtre qui sature (Ladder, Diode, drive) ou Distortion dans le rack : les harmoniques au-delà de Nyquist gardées par
        // la marge (repli au-dessus de 20 kHz) se mélangeraient dans la saturation et
        // retomberaient dans l audible ; pas de marge dans ce cas.
        let filt_nl = (0..2).any(|f| {
            let fi = &ix.filt[f];
            let kind = p[fi.type_] as usize;
            p[fi.on] > 0.5 && kind != 16 && (matches!(kind, 9 | 10 | 11) || p[fi.drive] > 0.001)
        }) || ext_nl
            || patch.fx.iter().any(|f| f.on && f.kind == crate::params::FxType::Distortion);

        // --- sub ---
        let mut sub_l = [0.0f32; CB2];
        let mut sub_r = [0.0f32; CB2];
        let sub_on = p[ix.sub_on] > 0.5;
        if sub_on {
            let sub_inc = |vp: f32, b: f32| 440.0 * (2.0f32).powf((vp + p[ix.sub_oct] * 12.0 + b + tune - 69.0) / 12.0) / (sr * fos as f32);
            let (inc0, inc1) = (sub_inc(vp0, bend0), sub_inc(v.pitch, bend));
            let shape = p[ix.sub_shape] as usize;
            let (lv0, lv1) = (val0(ix.sub_level), val(ix.sub_level));
            let ((a0, b0), (a1, b1)) = (pan_gains(val0(ix.sub_pan)), pan_gains(val(ix.sub_pan)));
            let rn = 1.0 / n as f32;
            for k in 0..n {
                let tk = (k + 1) as f32 * rn;
                let inc = inc0 + (inc1 - inc0) * tk;
                let level = lv0 + (lv1 - lv0) * tk;
                let (gl, gr) = (a0 + (a1 - a0) * tk, b0 + (b1 - b0) * tk);
                let t = v.sub_phase as f32;
                let s = match shape {
                    0 => (2.0 * std::f32::consts::PI * t).sin(),
                    1 => if t < 0.25 { 4.0 * t } else if t < 0.75 { 2.0 - 4.0 * t } else { 4.0 * t - 4.0 },
                    2 => 2.0 * t - 1.0 - poly_blep(t, inc),
                    3 => (if t < 0.5 { 1.0 } else { -1.0 }) + poly_blep(t, inc) - poly_blep((t + 0.5).fract(), inc),
                    _ => (if t < 0.25 { 1.0 } else { -1.0 }) + poly_blep(t, inc) - poly_blep((t + 0.75).fract(), inc),
                };
                sub_l[k] = s * level * gl;
                sub_r[k] = s * level * gr;
                v.sub_phase = (v.sub_phase + inc as f64).fract();
            }
            v.last[3] = sub_l[n - 1];
        }

        // --- bruit ---
        let mut nz_l = [0.0f32; CB_MAX];
        let mut nz_r = [0.0f32; CB_MAX];
        let noise_on = p[ix.noise_on] > 0.5;
        if noise_on {
            let kind = p[ix.noise_type] as usize;
            let (lv0, lv1) = (val0(ix.noise_level), val(ix.noise_level));
            let width = val(ix.noise_width);
            let pitch = val(ix.noise_pitch);
            let ((a0, b0), (a1, b1)) = (pan_gains(val0(ix.noise_pan)), pan_gains(val(ix.noise_pan)));
            for k in 0..cb {
                let tk = (k + 1) as f32 / cb as f32;
                let level = lv0 + (lv1 - lv0) * tk;
                let (gl, gr) = (a0 + (a1 - a0) * tk, b0 + (b1 - b0) * tk);
                let w0 = xrnd(&mut v.rng) * 2.0 - 1.0;
                let w1 = xrnd(&mut v.rng) * 2.0 - 1.0;
                let raw = [w0, w0 + (w1 - w0) * width];
                let mut out = [0.0f32; 2];
                for c in 0..2 {
                    let x = raw[c];
                    out[c] = match kind {
                        1 => {
                            let b = &mut v.noise.pink[c];
                            b[0] = 0.99886 * b[0] + x * 0.0555179;
                            b[1] = 0.99332 * b[1] + x * 0.0750759;
                            b[2] = 0.96900 * b[2] + x * 0.1538520;
                            b[3] = 0.86650 * b[3] + x * 0.3104856;
                            b[4] = 0.55000 * b[4] + x * 0.5329522;
                            b[5] = -0.7616 * b[5] - x * 0.0168980;
                            let y = b[0] + b[1] + b[2] + b[3] + b[4] + b[5] + b[6] + x * 0.5362;
                            b[6] = x * 0.115926;
                            y * 0.2
                        }
                        2 => {
                            v.noise.brown[c] = (v.noise.brown[c] + x * 0.04) * 0.995;
                            v.noise.brown[c] * 3.0
                        }
                        3 => if x.abs() > 1.0 - 0.02 * pitch * pitch { x.signum() } else { 0.0 },
                        4 => v.noise.hold[c],
                        5 => {
                            let y = x - v.noise.prev[c];
                            v.noise.prev[c] = x;
                            y * 0.5
                        }
                        _ => x,
                    };
                }
                if kind == 4 {
                    v.noise.hold_ph += 0.002 + pitch * pitch * 0.5;
                    if v.noise.hold_ph >= 1.0 {
                        v.noise.hold_ph -= 1.0;
                        v.noise.hold = raw;
                    }
                }
                nz_l[k] = out[0] * level * gl;
                nz_r[k] = out[1] * level * gr;
            }
            v.last[4] = nz_l[cb - 1];
        }

        // --- oscillateurs A, B, C ---
        // La modulation entre sources (warps FM/PM/AM/RM) est calculée à chaque échantillon :
        // sub et bruit sont rendus d'abord, puis A/B/C dans l'ordre de leurs dépendances, et le
        // modulateur est lu au même échantillon. Dans une boucle (A<->B, A par A) la valeur
        // bouclée a 1 échantillon de retard (FM à rétroaction classique).
        let mut osc_out = [[0.0f32; CB2]; 3];
        let mut osc_pan = [0.0f32; 3];
        let mut osc_route = [0usize; 3];
        let mut osc_on = [false; 3];
        let mut uni_l = [[0.0f32; CB2]; 3];
        let mut uni_r = [[0.0f32; CB2]; 3];
        enum Run<'a> {
            Off,
            // valeurs courantes + pas par échantillon (rampe d'un bloc à l'autre)
            Smp { s: &'a SampleData, rate: f64, drate: f64, lenf: f64, start: f64, end: f64, loop_mode: usize, ls: f64, le: f64, level: f32, dlevel: f32, gl: f32, dgl: f32, gr: f32, dgr: f32 },
            Wt {
                table: &'a Wavetable, wtpos: f32, dwt: f32, smooth: bool, w1: usize, w1a: f32, dw1: f32, w2: usize, w2a: f32, dw2: f32, nuni: usize,
                incs: [f64; MAX_UNI], dincs: [f64; MAX_UNI], gl: [f32; MAX_UNI], dgl: [f32; MAX_UNI], gr: [f32; MAX_UNI], dgr: [f32; MAX_UNI],
                levels: [(usize, f32); MAX_UNI],
                /// une rampe est en cours (sinon pas d'incréments par échantillon)
                ramp: bool,
            },
        }
        let mut runs: [Run; 3] = [Run::Off, Run::Off, Run::Off];
        let rn = 1.0 / n as f32;
        for o in 0..3 {
            let oi = &ix.osc[o];
            if p[oi.on] < 0.5 {
                continue;
            }
            osc_on[o] = true;
            osc_route[o] = p[oi.route] as usize;
            osc_pan[o] = val(oi.pan);
            let pitch_of = |vf: &dyn Fn(usize) -> f32, vp: f32, b: f32| -> f32 {
                let base_note = if p[oi.kt] > 0.5 { vp } else { 60.0 };
                base_note + vf(oi.oct) * 12.0 + vf(oi.semi) + vf(oi.fine) / 100.0 + vf(oi.coarse) + b + tune
            };
            let pitch = pitch_of(&val, v.pitch, bend);
            let pitch0 = pitch_of(&val0, vp0, bend0);
            let inc = 440.0 * (2.0f32).powf((pitch - 69.0) / 12.0) / sr;
            let inc0 = 440.0 * (2.0f32).powf((pitch0 - 69.0) / 12.0) / sr;
            let (level, level0) = (val(oi.level), val0(oi.level));
            if p[oi.type_] as usize == 1 {
                // ---- mode Sample ----
                if let Some(s) = &patch.samples[o] {
                    let len = s.data.len();
                    if len < 2 {
                        continue;
                    }
                    // positions en f64 : en f32, le pas est arrondi dès ~65 k échantillons (dérive de hauteur)
                    let root = p[oi.sroot] as f64;
                    let rate_of = |pt: f32| 2f64.powf((pt as f64 - root) / 12.0) * s.sr as f64 / (sr as f64 * fos as f64);
                    let (rate, rate0) = (rate_of(pitch), rate_of(pitch0));
                    let lenf = len as f64;
                    let start = (val(oi.sstart) as f64 * lenf).min(lenf - 2.0);
                    // fin exclusive : le dernier échantillon est joué (boucle sur tout le sample = longueur exacte)
                    let end = (val(oi.send) as f64 * lenf).clamp(start + 1.0, lenf);
                    let loop_mode = p[oi.sloop] as usize;
                    let ls = (val(oi.sls) as f64 * lenf).clamp(start, end - 1.0);
                    // aller-retour : le point de rebond est un échantillon (au plus le dernier)
                    let le_max = if loop_mode == 2 { end.min(lenf - 1.0).max(ls + 1.0) } else { end };
                    let le = (val(oi.sle) as f64 * lenf).clamp(ls + 1.0, le_max);
                    let (gl, gr) = pan_gains(osc_pan[o]);
                    let (gl0, gr0) = pan_gains(val0(oi.pan));
                    runs[o] = Run::Smp {
                        s,
                        rate: rate0,
                        drate: (rate - rate0) / n as f64,
                        lenf,
                        start,
                        end,
                        loop_mode,
                        ls,
                        le,
                        level: level0,
                        dlevel: (level - level0) * rn,
                        gl: gl0,
                        dgl: (gl - gl0) * rn,
                        gr: gr0,
                        dgr: (gr - gr0) * rn,
                    };
                }
                continue;
            }
            // ---- mode Wavetable ----
            let table: &Wavetable = &patch.tables[o];
            let (wtpos, wtpos0) = (val(oi.wtpos), val0(oi.wtpos));
            let smooth = p[oi.smooth] > 0.5;
            let w1 = p[oi.warp1] as usize;
            let (w1a, w1a0) = (val(oi.warp1amt), val0(oi.warp1amt));
            let w2 = p[oi.warp2] as usize;
            let (w2a, w2a0) = (val(oi.warp2amt), val0(oi.warp2amt));
            let nuni = (val(oi.uni) as usize).clamp(1, MAX_UNI);
            // pas, gains G/D (niveau et normalisation compris) de chaque voix d'unisson
            let unison = |vf: &dyn Fn(usize) -> f32, inc: f32| -> ([f64; MAX_UNI], [f32; MAX_UNI], [f32; MAX_UNI]) {
                let (detune, blend, width, pan) = (vf(oi.detune), vf(oi.blend), vf(oi.width), vf(oi.pan));
                let spread_ct = 100.0 * detune.powf(1.5);
                let mut incs = [0.0f64; MAX_UNI];
                let mut gl = [0.0f32; MAX_UNI];
                let mut gr = [0.0f32; MAX_UNI];
                let mut sumsq = 0.0;
                for u in 0..nuni {
                    let d = if nuni == 1 { 0.0 } else { -1.0 + 2.0 * u as f32 / (nuni - 1) as f32 };
                    incs[u] = inc as f64 / fos as f64 * 2f64.powf(d as f64 * spread_ct as f64 / 1200.0);
                    let w = 1.0 - (1.0 - blend) * d.abs();
                    let (a, b) = pan_gains((pan + d * width).clamp(-1.0, 1.0));
                    gl[u] = a * w;
                    gr[u] = b * w;
                    sumsq += w * w;
                }
                let norm = vf(oi.level) / sumsq.max(1e-6).sqrt();
                for u in 0..nuni {
                    gl[u] *= norm;
                    gr[u] *= norm;
                }
                (incs, gl, gr)
            };
            let (incs, gl, gr) = unison(&val, inc);
            let (incs0, gl0, gr0) = unison(&val0, inc0);
            let _ = (level, level0);
            let bw = warp_bw(w1, w1a).max(warp_bw(w2, w2a));
            let mut levels = [(0usize, 1.0f32); MAX_UNI];
            let mut dincs = [0.0f64; MAX_UNI];
            let mut dgl = [0.0f32; MAX_UNI];
            let mut dgr = [0.0f32; MAX_UNI];
            for u in 0..nuni {
                // niveau de mip choisi pour la plus haute des deux hauteurs (pas de repli en montée)
                let hi = incs[u].max(incs0[u]) as f32;
                levels[u] = if os && OS_NIVEAU_2X {
                    Wavetable::level_for(hi * bw, sr * fos as f32, false)
                } else {
                    Wavetable::level_for(hi * fos as f32 * bw, sr, w1 == 0 && w2 == 0 && !filt_nl)
                };
                dincs[u] = (incs[u] - incs0[u]) / n as f64;
                dgl[u] = (gl[u] - gl0[u]) * rn;
                dgr[u] = (gr[u] - gr0[u]) * rn;
            }
            runs[o] = Run::Wt {
                table,
                wtpos: wtpos0,
                dwt: (wtpos - wtpos0) * rn,
                smooth,
                w1,
                w1a: w1a0,
                dw1: (w1a - w1a0) * rn,
                w2,
                w2a: w2a0,
                dw2: (w2a - w2a0) * rn,
                nuni,
                incs: incs0,
                dincs,
                gl: gl0,
                dgl,
                gr: gr0,
                dgr,
                levels,
                ramp: wtpos != wtpos0 || w1a != w1a0 || w2a != w2a0 || (0..nuni).any(|u| dincs[u] != 0.0 || dgl[u] != 0.0 || dgr[u] != 0.0),
            };
        }
        // ordre de rendu : chaque oscillateur après ceux qui le modulent
        let mut deps = [[false; 3]; 3];
        for o in 0..3 {
            if let Run::Wt { w1, w2, .. } = &runs[o] {
                for w in [*w1, *w2] {
                    if let Some(j) = warp_source_osc(w) {
                        deps[o][j] = true;
                    }
                }
            }
        }
        let order = osc_order(&deps);
        // sans boucle de modulation, chaque oscillateur est rendu par bloc dans l'ordre de ses
        // dépendances (modulateur lu au même échantillon) ; avec boucle, rendu entrelacé.
        let acyclic = (0..3).all(|i| (0..3).all(|j| !deps[order[i]][j] || order[..i].contains(&j)));
        // valeurs de modulation courantes : [A, B, C, sub, bruit]
        let mut cur = v.last;
        for o in 0..3 {
            if osc_on[o] && matches!(runs[o], Run::Off) {
                cur[o] = 0.0;
            }
        }
        macro_rules! osc_step {
            ($o:expr, $k:expr) => {{
                let o: usize = $o;
                let k: usize = $k;
                let st = &mut v.osc[o];
                match &mut runs[o] {
                    Run::Off => {}
                    Run::Smp { s, rate, drate, lenf, start, end, loop_mode, ls, le, level, dlevel, gl, dgl, gr, dgr } => {
                        *rate += *drate;
                        *level += *dlevel;
                        *gl += *dgl;
                        *gr += *dgr;
                        let (rate, lenf, start, end, ls, le) = (*rate, *lenf, *start, *end, *ls, *le);
                        let pos = st.spos;
                        let out = if pos >= 0.0 && pos < lenf {
                            let (lv, sc, inv) = resample::pick(rate, s.levels());
                            let (below, above) = (st.slooped || st.sdir < 0.0, st.slooped || st.sdir > 0.0);
                            let edge = match *loop_mode {
                                1 => resample::Edge::Loop { ls, le, below, above },
                                2 => resample::Edge::Mirror { ls, le, below, above },
                                _ => resample::Edge::Zero,
                            };
                            let [y] = resample::read(kern, [s.level(lv)], pos * inv, sc, edge.scaled(inv));
                            y
                        } else {
                            0.0
                        };
                        let y = out * *level;
                        st.spos += rate * st.sdir;
                        if *loop_mode == 1 && st.sdir > 0.0 && st.spos >= le {
                            st.spos -= le - ls;
                            st.slooped = true;
                        } else if *loop_mode == 2 {
                            if st.sdir > 0.0 && st.spos >= le {
                                st.spos = le - (st.spos - le);
                                st.sdir = -1.0;
                                st.slooped = true;
                            } else if st.sdir < 0.0 && st.spos <= ls {
                                st.spos = ls + (ls - st.spos);
                                st.sdir = 1.0;
                                st.slooped = true;
                            }
                        } else if *loop_mode == 1 && st.sdir < 0.0 && st.spos <= ls {
                            st.spos += le - ls;
                            st.slooped = true;
                        } else if *loop_mode == 0 && (st.spos >= end || st.spos < start - 1.0) {
                            st.spos = lenf + 1.0; // fin : silence
                        }
                        osc_out[o][k] = y;
                        uni_l[o][k] = y * *gl;
                        uni_r[o][k] = y * *gr;
                        cur[o] = y;
                    }
                    Run::Wt { table, wtpos, dwt, smooth, w1, w1a, dw1, w2, w2a, dw2, nuni, incs, dincs, gl, dgl, gr, dgr, levels, ramp } => {
                        let ramp = *ramp;
                        if ramp {
                            *wtpos += *dwt;
                            *w1a += *dw1;
                            *w2a += *dw2;
                        }
                        let (w1, w1a, w2, w2a, nuni) = (*w1, *w1a, *w2, *w2a, *nuni);
                        let (wtpos, smooth): (f32, bool) = (*wtpos, *smooth);
                        // warp à sauts (Sync, PWM, Flip) seul dans sa chaîne : correction polyBLEP
                        let (bmode, bamt) = if w2 == 0 { (w1, w1a) } else if w1 == 0 { (w2, w2a) } else { (0, 0.0) };
                        let blep = matches!(bmode, 1 | 5 | 8) && bamt > 0.0;
                        // Smooth coupé : le passage d'une frame à l'autre est un saut de l'onde.
                        // Il est adouci sur 4 échantillons (primitive de la B-spline cubique) et
                        // retardé de 2 échantillons pour rester causal.
                        let nf = table.num_frames();
                        let mut xf: Option<(usize, usize, f32)> = None;
                        if !smooth && nf > 1 {
                            let fp = wtpos.clamp(0.0, 1.0) * (nf - 1) as f32;
                            let cur = (fp.round() as usize).min(nf - 1);
                            let prev_fp = st.wt_fp;
                            st.wt_fp = fp;
                            if prev_fp >= 0.0 {
                                let prev = (prev_fp.round() as usize).min(nf - 1);
                                if cur != prev {
                                    let b = if cur > prev { prev as f32 + 0.5 } else { prev as f32 - 0.5 };
                                    let d = ((fp - b) / (fp - prev_fp)).clamp(0.0, 1.0);
                                    st.wt_from = if st.wt_k > 0 { st.wt_to } else { prev };
                                    st.wt_to = cur;
                                    st.wt_d = d;
                                    st.wt_k = 1;
                                }
                            }
                            if st.wt_k > 0 {
                                let t = st.wt_d + st.wt_k as f32 - 3.0;
                                xf = Some((st.wt_from, st.wt_to, bspline3_cdf(t)));
                                st.wt_k = if st.wt_k >= 4 { 0 } else { st.wt_k + 1 };
                            }
                        }
                        let mut sl = 0.0;
                        let mut srr = 0.0;
                        let mut mono = 0.0;
                        for u in 0..nuni {
                            if ramp {
                                incs[u] += dincs[u];
                                gl[u] += dgl[u];
                                gr[u] += dgr[u];
                            }
                            let phd = st.phases[u];
                            let ph = phd as f32;
                            let (ph1, a1) = if w1 != 0 { warp(ph, w1, w1a, &cur) } else { (ph, 1.0) };
                            let (ph2, a2) = if w2 != 0 { warp(ph1, w2, w2a, &cur) } else { (ph1, 1.0) };
                            let mut s = if let Some((fa, fb, wx)) = xf {
                                let (pa, pb) = (fa as f32 / (nf - 1) as f32, fb as f32 / (nf - 1) as f32);
                                let sa = table.read_mix(ph2, pa, levels[u].0, levels[u].1, false);
                                let sb = table.read_mix(ph2, pb, levels[u].0, levels[u].1, false);
                                sa + (sb - sa) * wx
                            } else {
                                table.read_mix(ph2, wtpos, levels[u].0, levels[u].1, smooth)
                            } * a1
                                * a2;
                            if blep {
                                s += warp_blep(table, ph, incs[u] as f32, bmode, bamt, wtpos, levels[u], smooth);
                            }
                            sl += s * gl[u];
                            srr += s * gr[u];
                            mono += s;
                            let mut np = phd + incs[u];
                            if np >= 1.0 {
                                np -= 1.0;
                            }
                            st.phases[u] = np;
                        }
                        uni_l[o][k] = sl;
                        uni_r[o][k] = srr;
                        let y = mono / nuni as f32;
                        osc_out[o][k] = y;
                        cur[o] = y;
                    }
                }
            }};
        }
        // bornes constantes ($n, $f) : une version de boucle par taux (1× / 2×)
        macro_rules! osc_all {
            ($n:expr, $f:expr) => {{
                if acyclic {
                    let mut done = [false; 3];
                    for &o in &order {
                        for k in 0..$n {
                            if sub_on {
                                cur[3] = sub_l[k];
                            }
                            if noise_on {
                                cur[4] = nz_l[k / $f];
                            }
                            for j in 0..3 {
                                if done[j] {
                                    cur[j] = osc_out[j][k];
                                }
                            }
                            osc_step!(o, k);
                        }
                        done[o] = true;
                    }
                } else {
                    for k in 0..$n {
                        if sub_on {
                            cur[3] = sub_l[k];
                        }
                        if noise_on {
                            cur[4] = nz_l[k / $f];
                        }
                        for &o in &order {
                            osc_step!(o, k);
                        }
                    }
                }
            }};
        }
        if os {
            osc_all!(2 * cb, 2);
        } else {
            osc_all!(cb, 1);
        }
        for o in 0..3 {
            if osc_on[o] {
                v.last[o] = osc_out[o][n - 1];
            }
        }

        // --- routage vers bus ---
        // En mode ×2, oscillateurs et sub sont sommés à 2× puis décimés (seulement les canaux
        // utilisés, plus ceux qui se vident encore) ; le bruit reste rendu à sr.
        let bus = &mut self.bus;
        let sub_route = p[ix.sub_route] as usize;
        if os {
            let mut bus2 = [[0.0f32; CB2]; 6];
            let mut used = [false; 6];
            for o in 0..3 {
                if osc_on[o] {
                    route_add(&mut bus2, &mut used, osc_route[o], &uni_l[o][..n], &uni_r[o][..n]);
                }
            }
            if sub_on {
                route_add(&mut bus2, &mut used, sub_route, &sub_l[..n], &sub_r[..n]);
            }
            for ch in 0..6 {
                if used[ch] || v.dec_live[ch] {
                    v.dec[ch].process_add(&bus2[ch][..n], &mut bus[ch]);
                }
                v.dec_live[ch] = used[ch];
            }
        } else {
            let mut used = [false; 6];
            for o in 0..3 {
                if osc_on[o] {
                    route_add(bus, &mut used, osc_route[o], &uni_l[o][..cb], &uni_r[o][..cb]);
                }
            }
            if sub_on {
                route_add(bus, &mut used, sub_route, &sub_l[..cb], &sub_r[..cb]);
            }
        }
        if noise_on {
            let mut used = [false; 6];
            route_add(bus, &mut used, p[ix.noise_route] as usize, &nz_l[..cb], &nz_r[..cb]);
        }

        // --- filtres ---
        let series = p[ix.filt_routing] < 0.5;
        let note_off = v.pitch - 60.0;
        let note_off0 = vp0 - 60.0;
        // (actif, type, coupure, réso, drive, mix, gain G, gain D) en début et fin de bloc
        let mut fparams = [(false, 0usize, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32); 2];
        let mut fparams0 = fparams;
        for f in 0..2 {
            let fi = &ix.filt[f];
            let mk = |vf: &dyn Fn(usize) -> f32, no: f32| {
                let cutoff = vf(fi.cutoff) * (2.0f32).powf(no / 12.0 * vf(fi.kt));
                let pan = vf(fi.pan);
                let (pl, pr) = if pan != 0.0 { pan_gains(pan) } else { (1.0, 1.0) };
                let lvl = vf(fi.level);
                (p[fi.on] > 0.5, p[fi.type_] as usize, cutoff, vf(fi.res), vf(fi.drive), vf(fi.mix), lvl * pl, lvl * pr)
            };
            fparams[f] = mk(&val, note_off);
            fparams0[f] = mk(&val0, note_off0);
        }
        // ×4 par filtre : types Ladder/Diode (saturation dans la boucle) ou drive réglé ; décidé
        // par le type et le réglage du drive (pas par sa modulation) : pas de bascule en cours de note.
        // Bitcrush LP exclu (son repli fait partie du son).
        for f in 0..2 {
            let fi = &ix.filt[f];
            let kind = p[fi.type_] as usize;
            let on = os_enabled && p[fi.on] > 0.5 && kind != 16 && (matches!(kind, 9 | 10 | 11) || p[fi.drive] > 0.001);
            let fac = if on { filt_fac } else { 1 };
            if fac != v.fos_on[f] {
                v.fos_on[f] = fac;
                for o in v.fos[f].iter_mut() {
                    o.reset();
                }
                for flt in v.filt[f].iter_mut() {
                    flt.set_rate(fac as f32 * sr);
                }
            }
        }
        let fos_on = v.fos_on;
        let framp = fparams0 != fparams;
        let vel_amp = p[ix.vel_amp];
        let vel_gain = 1.0 - vel_amp * (1.0 - v.vel);
        let fade_step = dt / STEAL_FADE;
        // option anti-clic : fondu en cosinus de 0,3 ms au départ de la note
        let ac_len = if p[ix.anti_click] > 0.5 { (ANTI_CLIC_S / dt).max(1.0) as u32 } else { 0 };
        // retrait du continu seulement si un étage de la voix en produit (choix discrets) :
        // warp (phase non linéaire, AM/RM), sub pulse 25 %, bruit Crackle, filtre Diode.
        // Les sources propres restent intactes (pas de déphasage dans le grave).
        let dc_on = (0..3).any(|o| {
            let ox = &ix.osc[o];
            p[ox.on] > 0.5 && p[ox.level] > 0.0 && p[ox.type_] < 0.5 && (p[ox.warp1] >= 0.5 || p[ox.warp2] >= 0.5)
        }) || (p[ix.sub_on] > 0.5 && p[ix.sub_shape] as usize == 4)
            || (p[ix.noise_on] > 0.5 && p[ix.noise_type] as usize == 3)
            || (0..2).any(|f| p[ix.filt[f].on] > 0.5 && p[ix.filt[f].type_] as usize == 11);
        let mut f1_out = [0.0f32; 2];
        let mut last_env = 0.0;
        for k in 0..cb {
            let mut out = [0.0f32; 2];
            let tk = (k + 1) as f32 / cb as f32;
            let lerp = |a: &(bool, usize, f32, f32, f32, f32, f32, f32), b: &(bool, usize, f32, f32, f32, f32, f32, f32)| {
                let m = |x: f32, y: f32| x + (y - x) * tk;
                (b.0, b.1, m(a.2, b.2), m(a.3, b.3), m(a.4, b.4), m(a.5, b.5), m(a.6, b.6), m(a.7, b.7))
            };
            let fpk = if framp { [lerp(&fparams0[0], &fparams[0]), lerp(&fparams0[1], &fparams[1])] } else { fparams };
            // filtre 1
            let run = |filt: &mut [Filter; 2], os: Option<(&mut [IirOs4; 2], usize)>, fp: &(bool, usize, f32, f32, f32, f32, f32, f32), x: [f32; 2]| -> [f32; 2] {
                let (on, kind, cut, res, drive, mix, gl, gr) = *fp;
                if !on {
                    return x;
                }
                let (y0, y1) = if let Some((os, fac)) = os {
                    let mut y = [0.0f32; 2];
                    for c in 0..2 {
                        let fl = &mut filt[c];
                        y[c] = if fac == 4 {
                            os[c].process(x[c], |u| fl.tick(u, kind, cut, res, drive))
                        } else {
                            os[c].process2(x[c], |u| fl.tick(u, kind, cut, res, drive))
                        };
                    }
                    (y[0], y[1])
                } else {
                    (filt[0].tick(x[0], kind, cut, res, drive), filt[1].tick(x[1], kind, cut, res, drive))
                };
                [(x[0] + (y0 - x[0]) * mix) * gl, (x[1] + (y1 - x[1]) * mix) * gr]
            };
            let in1 = [bus[0][k], bus[1][k]];
            let in2 = [bus[2][k], bus[3][k]];
            let [fo0, fo1] = &mut v.fos;
            let os0 = if fos_on[0] > 1 { Some((fo0, fos_on[0])) } else { None };
            let os1 = if fos_on[1] > 1 { Some((fo1, fos_on[1])) } else { None };
            if series {
                let a = run(&mut v.filt[0], os0, &fpk[0], in1);
                let b = run(&mut v.filt[1], os1, &fpk[1], [a[0] + in2[0], a[1] + in2[1]]);
                out[0] += b[0];
                out[1] += b[1];
                f1_out = a;
            } else {
                let a = run(&mut v.filt[0], os0, &fpk[0], in1);
                let b = run(&mut v.filt[1], os1, &fpk[1], in2);
                out[0] += a[0] + b[0];
                out[1] += a[1] + b[1];
                f1_out = a;
            }
            out[0] += bus[4][k];
            out[1] += bus[5][k];
            let d0 = v.dcb[0].tick(out[0]);
            let d1 = v.dcb[1].tick(out[1]);
            if dc_on {
                out = [d0, d1];
            }
            let env = v.env_buf[0][k];
            last_env = env;
            let mut g = env * vel_gain;
            if v.t_start < ac_len {
                g *= 0.5 - 0.5 * (std::f32::consts::PI * v.t_start as f32 / ac_len as f32).cos();
            }
            v.t_start = v.t_start.saturating_add(1);
            if v.fading {
                v.fade = (v.fade - fade_step).max(0.0);
                g *= v.fade;
            }
            self.out_l[k] += out[0] * g;
            self.out_r[k] += out[1] * g;
        }
        let _ = (f1_out, last_env);
        // nettoyage des valeurs non finies (sécurité)
        if !self.out_l[cb - 1].is_finite() || !self.out_r[cb - 1].is_finite() {
            v.reset_filters();
            self.out_l = [0.0; CB_MAX];
            self.out_r = [0.0; CB_MAX];
        }
        if v.envs[0].is_idle() {
            v.active = false;
        }
        let _ = fast_tanh(0.0);
    }
}

pub fn lfo_hz(rate: f32, sync_ix: usize, bpm: f32) -> f32 {
    let beats = SYNC_DIVS.get(sync_ix).map(|d| d.1).unwrap_or(0.0);
    if beats <= 0.0 {
        rate
    } else {
        bpm / 60.0 / beats
    }
}

/// Rend une note seule hors-ligne (pour la bibliothèque) : renvoie (gauche, droite).
pub fn render_note(patch: &Patch, sr: f32, note: u8, vel: f32, hold_s: f32, max_tail_s: f32, bpm: f32) -> (Vec<f32>, Vec<f32>) {
    super::sans_denormaux(|| render_note_ftz(patch, sr, note, vel, hold_s, max_tail_s, bpm))
}

fn render_note_ftz(patch: &Patch, sr: f32, note: u8, vel: f32, hold_s: f32, max_tail_s: f32, bpm: f32) -> (Vec<f32>, Vec<f32>) {
    let mut s = Synth::new(sr, PreparedPatch::new(patch.clone(), sr, true));
    s.set_bpm(bpm);
    s.set_profil(super::Profil::EXPORT);
    let hold = (hold_s * sr) as usize;
    let max = hold + (max_tail_s * sr) as usize;
    let mut l = Vec::with_capacity(max);
    let mut r = Vec::with_capacity(max);
    let mut bl = [0.0f32; 256];
    let mut br = [0.0f32; 256];
    s.note_on(note, vel);
    let mut silent_run = 0usize;
    let thresh = 10f32.powf(-90.0 / 20.0);
    while l.len() < max {
        if l.len() >= hold && s.voices.iter().any(|v| v.gate) {
            s.note_off(note);
        }
        s.process(&mut bl, &mut br);
        let mut loud = false;
        for k in 0..256 {
            if bl[k].abs() > thresh || br[k].abs() > thresh {
                loud = true;
            }
        }
        l.extend_from_slice(&bl);
        r.extend_from_slice(&br);
        if l.len() > hold && !loud && s.active_voices() == 0 {
            silent_run += 256;
            if silent_run > (sr * 0.05) as usize {
                break;
            }
        } else {
            silent_run = 0;
        }
    }
    // retire la fin silencieuse
    let mut end = l.len();
    while end > 1 && l[end - 1].abs() <= thresh && r[end - 1].abs() <= thresh {
        end -= 1;
    }
    l.truncate(end);
    r.truncate(end);
    let _ = params::num_params();
    (l, r)
}

#[cfg(test)]
mod tests {
    use super::*;


    /// Rend 1 s d'une note avec un LFO rapide sur la coupure et le niveau, buffer de 100.
    fn rendu_profil(q: Option<crate::dsp::Profil>) -> Vec<f32> {
        let mut p = Patch::default();
        p.set("filt1.on", 1.0);
        p.set("filt1.type", 9.0);
        p.set("filt1.drive", 0.3);
        p.set("lfo1.sync", 0.0);
        p.set("lfo1.rate", 9.0);
        p.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(params::pid("filt1.cutoff")), amt: 0.4, bipolar: true, aux: None, curve: 0.0, bypass: false });
        p.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(params::pid("A.level")), amt: 0.3, bipolar: true, aux: None, curve: 0.0, bypass: false });
        let sr = 48000.0;
        let mut s = Synth::new(sr, PreparedPatch::new(p, sr, true));
        if let Some(q) = q {
            s.set_profil(q);
        }
        s.note_on(48, 0.9);
        let (mut l, mut r) = (vec![0.0f32; 100], vec![0.0f32; 100]);
        let mut out = Vec::new();
        for _ in 0..480 {
            s.process(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
        out
    }

    #[test]
    fn profils_de_qualite() {
        use crate::dsp::Profil;
        let def = rendu_profil(None);
        let max = rendu_profil(Some(Profil::MAXIMALE));
        let exp = rendu_profil(Some(Profil::EXPORT));
        let eco = rendu_profil(Some(Profil::ECONOME));
        // Maximale = réglage par défaut (étape 7bis)
        assert!(def == max);
        let pk = max.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        assert!(pk > 0.05, "silence {pk}");
        // spectre par octaves (62,5 Hz .. 16 kHz) de la partie tenue
        let bandes = |x: &[f32]| -> Vec<f64> {
            use rustfft::{num_complex::Complex64, FftPlanner};
            let n = 32768;
            let o = 9600;
            let mut b: Vec<Complex64> = (0..n)
                .map(|i| Complex64::new(x[o + i] as f64 * (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()), 0.0))
                .collect();
            FftPlanner::new().plan_fft_forward(n).process(&mut b);
            (0..9)
                .map(|k| {
                    let (f1, f2) = (62.5 * 2f64.powi(k), 125.0 * 2f64.powi(k));
                    let (i1, i2) = ((f1 / 48000.0 * n as f64) as usize, (f2 / 48000.0 * n as f64) as usize);
                    10.0 * b[i1..i2].iter().map(|c| c.norm_sqr()).sum::<f64>().max(1e-30).log10()
                })
                .collect()
        };
        let bm = bandes(&max);
        for (nom, x) in [("export", &exp), ("économe", &eco)] {
            assert!(x.iter().all(|v| v.is_finite()), "{nom}");
            assert!(*x != max, "{nom} : profil sans effet");
            let bx = bandes(x);
            // octaves audibles (à moins de 60 dB du maximum) : même équilibre à 0,5 dB près
            let top = bm.iter().cloned().fold(f64::MIN, f64::max);
            let d = bm.iter().zip(&bx).filter(|(a, _)| **a > top - 60.0).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            println!("{nom} / maximale : écart max par octave {d:.2} dB");
            assert!(d < 0.5, "{nom} : {d:.2} dB");
        }
    }
    use crate::dsp::patch::factory_presets;

    /// Part d'énergie au-dessus de 5 kHz (dB) d'une fenêtre de Hann autour de `centre`.
    fn hf_db(x: &[f32], centre: usize, sr: f32) -> f64 {
        use rustfft::{num_complex::Complex64, FftPlanner};
        let n = 4096;
        let mut b: Vec<Complex64> = (0..n)
            .map(|i| {
                let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
                Complex64::new(x[centre - n / 2 + i] as f64 * w, 0.0)
            })
            .collect();
        FftPlanner::<f64>::new().plan_fft_forward(n).process(&mut b);
        let k5 = (5000.0 / sr as f64 * n as f64) as usize;
        let tot: f64 = b[..n / 2].iter().map(|c| c.norm_sqr()).sum();
        let hf: f64 = b[k5..n / 2].iter().map(|c| c.norm_sqr()).sum();
        10.0 * (hf / tot).max(1e-30).log10()
    }

    /// Sinus tenu ; à 0,3 s, nouveau patch où `change` a modifié des réglages.
    fn tourne(change: &dyn Fn(&mut Patch)) -> (Vec<f32>, Synth, Patch) {
        let sr = 48000.0;
        let mut p = Patch::default();
        p.tables[0] = crate::dsp::patch::builtin_table("Sine");
        p.table_refs[0] = crate::dsp::patch::TableRef::Builtin("Sine".into());
        p.set("A.uni", 1.0);
        p.set("filt1.on", 0.0);
        p.set("filt2.on", 0.0);
        p.fx.clear();
        p.mods.clear();
        let mut s = Synth::new(sr, PreparedPatch::new(p.clone(), sr, true));
        s.note_on(60, 1.0);
        let mut out = Vec::new();
        let (mut l, mut r) = (vec![0.0f32; 128], vec![0.0f32; 128]);
        while out.len() < 28800 {
            if out.len() == 14336 {
                let mut q = p.clone();
                change(&mut q);
                let _ = s.set_patch(PreparedPatch::new(q.clone(), sr, false));
                p = q;
            }
            s.process(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
        (out, s, p)
    }

    #[test]
    fn anti_clic_au_depart() {
        // scie, attaque nulle : le départ claque ; avec l'option, fondu de 0,3 ms puis identique
        let mut p = Patch::default();
        p.set("env1.attack", 0.0);
        p.set("filt1.on", 0.0);
        p.set("filt2.on", 0.0);
        p.fx.clear();
        p.mods.clear();
        let (a, _) = render_note(&p, 48000.0, 60, 1.0, 0.2, 0.1, 120.0);
        p.set("voice.antiClick", 1.0);
        let (b, _) = render_note(&p, 48000.0, 60, 1.0, 0.2, 0.1, 120.0);
        let pk = a.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let saut = |x: &[f32]| x[0].abs() / pk;
        assert!(saut(&a) > 0.05, "le départ devrait claquer sans l'option : {}", saut(&a));
        assert!(saut(&b) < 0.01, "départ adouci : {}", saut(&b));
        assert!(a[100..2000].iter().zip(&b[100..2000]).all(|(x, y)| (x - y).abs() < 1e-6));
    }

    #[test]
    fn bouton_tourne_sans_clic() {
        // niveau 1 → 0,25 d'un coup (un seul réglage) : il glisse, pas de clic
        let (y, s, p) = tourne(&|q| q.set("A.level", 0.25));
        let c = hf_db(&y, 14336 + 256, 48000.0);
        assert!(c < -80.0, "clic : {c:.1} dB au-dessus de 5 kHz");
        // la valeur finale est atteinte exactement
        let i = crate::params::pid("A.level");
        assert_eq!(s.patch().p[i], p.p[i]);
        // contrôle : le même saut sans glissement (changement de preset simulé) claque
        let (y2, _, _) = tourne(&|q| {
            q.set("A.level", 0.25);
            for k in ["A.detune", "A.blend", "A.width", "B.level", "C.level", "sub.level", "noise.level"] {
                q.set(k, 0.123);
            }
        });
        let c2 = hf_db(&y2, 14336 + 256, 48000.0);
        eprintln!("bouton : {c:.1} dB lissé, {c2:.1} dB sans glissement");
        assert!(c2 > c + 20.0, "le contrôle devrait claquer : {c2:.1} / {c:.1} dB");
        // un choix discret change tout de suite
        let (_, s3, p3) = tourne(&|q| q.set("A.oct", 1.0));
        let j = crate::params::pid("A.oct");
        assert_eq!(s3.patch().p[j], p3.p[j]);
    }

    fn render(p: &Patch, chunk: usize) -> Vec<f32> {
        let sr = 48000.0;
        let mut s = Synth::new(sr, PreparedPatch::new(p.clone(), sr, true));
        let mut out = Vec::new();
        let mut l = vec![0.0; chunk];
        let mut r = vec![0.0; chunk];
        let total = 48000;
        let mut t = 0;
        while t < total {
            // événements à des positions fixes, appliqués entre deux appels
            if t == 0 {
                s.note_on(48, 0.9);
            }
            if t >= 24000 && t < 24000 + chunk {
                s.note_off(48);
            }
            s.process(&mut l, &mut r);
            out.extend_from_slice(&l);
            t += chunk;
        }
        out
    }

    #[test]
    fn presets_sonnent_sans_nan() {
        for p in factory_presets() {
            let out = render(&p, 128);
            assert!(out.iter().all(|x| x.is_finite()), "{}", p.name);
            let pk = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
            assert!(pk > 0.01, "{} muet", p.name);
            assert!(pk < 8.0, "{} trop fort : {pk}", p.name);
        }
    }

    #[test]
    fn rendu_independant_du_buffer() {
        // Même résultat avec des buffers de 64 et 512 (événements alignés sur 512)
        for p in factory_presets() {
            let a = render(&p, 64);
            let b = render(&p, 512);
            let n = a.len().min(b.len());
            // les note_off tombent au même endroit car 24000 est multiple de 64 et non de 512 :
            // on compare donc la partie avant le relâchement
            for i in 0..23000 {
                assert!((a[i] - b[i]).abs() < 1e-6, "{} diffère à {i}", p.name);
            }
            let _ = n;
        }
    }

    #[test]
    fn note_isolee() {
        let p = &factory_presets()[0];
        let (l, _) = render_note(p, 44100.0, 36, 1.0, 0.2, 5.0, 120.0);
        assert!(l.len() > 4410 && l.len() < 44100 * 6);
    }

    #[test]
    fn bruit_identique_en_mode_x2() {
        // le bruit reste rendu à sr : une voix passée en ×2 (warp sur A muet) donne le même bruit
        let mk = |warp: f32| {
            let mut p = Patch::default();
            p.set("A.level", 0.0);
            p.set("A.warp1", warp);
            p.set("A.warp1amt", 0.5);
            p.set("noise.on", 1.0);
            p.set("filt1.on", 0.0);
            p
        };
        let a = render(&mk(0.0), 128);
        let b = render(&mk(1.0), 128);
        assert!(a.iter().any(|x| x.abs() > 0.01));
        assert_eq!(a, b);
    }

    #[test]
    fn x2_sans_queue_entre_notes() {
        // une voix réutilisée en ×2 doit sonner exactement comme une voix neuve :
        // le décimateur ne garde rien de la note précédente
        let mut p = Patch::default();
        p.set("A.warp1", 1.0);
        p.set("A.warp1amt", 0.5);
        p.set("A.rand", 0.0);
        p.set("filt1.on", 0.0);
        p.set("voice.poly", 1.0);
        let sr = 48000.0;
        let pp = || PreparedPatch::new(p.clone(), sr, true);
        let (mut l, mut r) = (vec![0.0f32; 16], vec![0.0f32; 16]);
        let mut s = Synth::new(sr, pp());
        s.note_on(60, 1.0);
        for _ in 0..200 {
            s.process(&mut l, &mut r);
        }
        s.all_notes_off();
        for _ in 0..3000 {
            s.process(&mut l, &mut r);
        }
        assert_eq!(s.active_voices(), 0);
        let mut neuf = Synth::new(sr, pp());
        let (mut l2, mut r2) = (vec![0.0f32; 16], vec![0.0f32; 16]);
        s.note_on(72, 1.0);
        neuf.note_on(72, 1.0);
        for _ in 0..20 {
            s.process(&mut l, &mut r);
            neuf.process(&mut l2, &mut r2);
            assert_eq!(l, l2);
        }
    }
}
