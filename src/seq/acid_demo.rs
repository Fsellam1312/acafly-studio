//! Projet de démonstration « Acid Tekno Sourcé » : tous les sons sont conçus dans la Forge.
//! Chaque valeur vient d'une source, ou porte la mention « CHOIX » quand aucune source n'en donne.
//!
//! Sources :
//! [W]  Robin Whittle, Devil Fish Manual (mesures de la TB-303 d'origine) et
//!      « 303-slide » (timing du séquenceur), firstpr.com.au/rwi/dfish/
//! [SS] Gordon Reid, Synth Secrets « Practical Bass Drum Synthesis », Sound On Sound 02/2002
//! [WE] Werner, Abel, Smith, « The TR-808 Cymbal: a Physically-Informed, Circuit-Bendable,
//!      Digital Model », ICMC-SMC 2014 (oscillateurs et filtres du banc métallique)
//! [AF1] Audiofanzine, « Le thread Hardtek/Hardcore » (Electribe 2) : kick sur EG pitch qui
//!      descend « pratiquement à 40 Hz », limiteur sur le kick
//! [AF2] Audiofanzine, « [Hardtek] kick + basse qui galope » (EMX) : attaque au plus court ;
//!      basse en carré, LPF plutôt que BPF ; motif K---k---k---k--- / basse -BBB-BBB-BBB-BBB ;
//!      sidechain
//! [GP] guettapen.com, « Fabriquer votre propre kick à partir d'un VST » : sinus de 500 Hz–1 kHz
//!      vers 49–60 Hz, exponentiel, en moins de 100 ms ; clic = bruit blanc en passe-bande vers
//!      3–4 kHz, très court ; sustain 0, decay 227 ms
//! [KV] KVR, « Emulating the TR-909(808) clap » : bruit blanc, passe-bande ≈ 1140 Hz,
//!      Q ≈ 1,95, enveloppe déclenchée 4 fois à ≈ 11 ms d'intervalle
//! [AM] Attack Magazine, « Driven 909 » : ride en doubles-croches, vélocité réduite sur les
//!      temps et les contretemps
//! [MR] MusicRadar, « The producer's guide to the Roland TB-303 » : choisir une tonalité, ajouter
//!      notes et déclenchements au hasard, semer accents, slides et octaves, sans en abuser ;
//!      motif de 12 pas sur un kick 4/4 = « classic acid techno trick » ; distorsion (overdrive)
//!      puis delay
//! [CM] MusicRadar / Computer Music 216, « 9 ways to make better techno » : kick 4/4, clap ou
//!      caisse claire sur 2 et 4, charley ouvert sur le contretemps
//! [WK] Wikipédia, Free tekno : 150–185 BPM, kick répétitif et martelé
//!
//! `ACAFLY_ACID=dossier cargo test --release creer_projet_acid -- --ignored --nocapture`

#![cfg(test)]

use super::model::*;
use crate::dsp::patch::{builtin_table, FxSlot, ModDst, ModRow, Patch, TableRef};
use crate::params::{pid, FxType, ModSrc};

/// Double-croche (PPQ = 960 par noire).
const S16: i64 = PPQ / 4;
/// [W] porte d'une note normale : 3,5 impulsions d'horloge sur 6 par double-croche.
const GATE: i64 = S16 * 35 / 60;
/// Vélocités : accent / normale. La normale est presque nulle pour que les lignes
/// « × vélocité » de la matrice n'agissent que sur les accents (le 303 : accent oui ou non).
const ACC: f32 = 1.0;
const NRM: f32 = 0.05;

// Fa phrygien ; [MR] dit « choisir une tonalité » : laquelle = CHOIX.
const F1: u8 = 29;
const F2: u8 = 41;
const PHRYGIEN: [u8; 7] = [0, 1, 3, 5, 7, 8, 10];

fn m(src: ModSrc, dst: &str, amt: f32, aux: Option<ModSrc>) -> ModRow {
    ModRow { src, dst: ModDst::Param(pid(dst)), amt, bipolar: false, aux, curve: 0.0, bypass: false }
}

fn fx(p: &mut Patch, kind: FxType, vals: &[(&str, f32)]) {
    let id = p.next_fx_id();
    let mut s = FxSlot::new(kind, id);
    for (k, v) in vals {
        s.p[kind.param_index(k)] = *v;
    }
    p.fx.push(s);
}

fn base(name: &str, cat: &str) -> Patch {
    let mut p = Patch::default();
    p.name = name.into();
    p.category = cat.into();
    for o in ["A", "B", "C"] {
        p.set(&format!("{o}.uni"), 1.0);
        p.set(&format!("{o}.rand"), 0.0);
        p.set(&format!("{o}.phase"), 0.0);
    }
    p.set("filt1.on", 0.0);
    p
}

fn sinus(p: &mut Patch, o: usize) {
    p.tables[o] = builtin_table("Sine");
    p.table_refs[o] = TableRef::Builtin("Sine".into());
}

/// Demi-tons de `f` par rapport à la note 60 (261,63 Hz) : oscillateur sans suivi de clavier.
fn st(f: f64) -> f32 {
    (12.0 * (f / 261.6256).log2()) as f32
}

/// Kick : [SS] oscillateur sinus, hauteur par une enveloppe à attaque instantanée, VCA,
/// clic de bruit ; [GP] de ≈ 600 Hz à la fondamentale, exponentiel, en moins de 100 ms, clic en
/// passe-bande 3–4 kHz, decay 227 ms ; [AF1] fin vers 40 Hz → Fa1 = 43,65 Hz ; [AF1] limiteur.
fn kick() -> Patch {
    let mut p = base("Kick Tekno", "Kick");
    sinus(&mut p, 0);
    p.set("A.level", 1.0);
    p.set("A.route", 3.0);
    // VCA : attaque au plus court [AF2], sustain 0 et decay 227 ms [GP]
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.227);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.02);
    // hauteur : 600 Hz → 43,65 Hz = +45,3 demi-tons [GP][AF1], exponentiel, fini avant 100 ms [GP]
    p.set("env2.attack", 0.0);
    p.set("env2.decay", 0.09);
    p.set("env2.sustain", 0.0);
    p.set("env2.dcurve", -0.85);
    p.mods.push(m(ModSrc::Env(1), "A.coarse", (12.0 * (600.0f32 / 43.65).log2()) / 96.0, None));
    // clic : bruit blanc en passe-bande 3–4 kHz, très court [GP] ; niveau, durée : CHOIX
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.0);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 3500.0);
    p.set("filt1.res", 0.1);
    p.set("env3.attack", 0.0);
    p.set("env3.decay", 0.004);
    p.set("env3.sustain", 0.0);
    p.mods.push(m(ModSrc::Env(2), "noise.level", 0.4, None));
    p.set("voice.mono", 1.0);
    p.set("voice.velAmp", 0.0);
    // [AF1] limiteur sur le kick : écrêtage doux en sortie ; quantité : CHOIX
    fx(&mut p, FxType::Distortion, &[("mode", 1.0), ("drive", 0.3), ("mix", 1.0), ("out", -4.0)]);
    p
}

/// Basse : [AF2] carré, passe-bas, une note par temps qui dure les 3 doubles-croches entre les
/// kicks, mise en forme par le sidechain. Note (Fa1, celle du kick), coupure : CHOIX.
fn basse() -> Patch {
    let mut p = base("Basse Tekno", "Bass");
    p.set("A.wtpos", 1.0);
    p.set("A.level", 0.8);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 1.0);
    p.set("filt1.cutoff", 220.0);
    p.set("filt1.res", 0.15);
    p.set("env1.attack", 0.002);
    p.set("env1.decay", 0.0);
    p.set("env1.sustain", 1.0);
    p.set("env1.release", 0.02);
    p.set("voice.mono", 1.0);
    p.set("voice.velAmp", 0.3);
    p
}

/// Charleys : [WE] banc métallique de la 808, oscillateurs carrés de 205,3 / 304,4 / 369,6 /
/// 522,7 / 540 / 800 Hz, partagés par cymbale, charleys et cowbell. Les filtres (passe-bande
/// 7100 Hz, passe-haut résonant ≈ 10,5 kHz) sont mesurés sur la CYMBALE : transposés au
/// charley, NON VALIDÉ. La Forge a 3 oscillateurs : les trois plus aigus. Déclins : CHOIX.
fn hat(open: bool) -> Patch {
    let mut p = base(if open { "Hat Ouvert 808" } else { "Hat Fermé 808" }, "Hat");
    for (o, f) in [("A", 800.0), ("B", 540.0), ("C", 522.7)] {
        p.set(&format!("{o}.on"), 1.0);
        p.set(&format!("{o}.wtpos"), 1.0);
        p.set(&format!("{o}.kt"), 0.0);
        p.set(&format!("{o}.coarse"), st(f));
        p.set(&format!("{o}.level"), 0.6);
    }
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 7100.0);
    p.set("filt1.res", 0.2);
    // [WE] chaque bande passe ensuite dans un passe-haut Sallen-Key, résonant vers 10,5 kHz
    // (mesuré sur la cymbale, appliqué au charley qui partage le circuit) ; résonance : CHOIX
    p.set("filt2.on", 1.0);
    p.set("filt2.type", 2.0);
    p.set("filt2.cutoff", 10500.0);
    p.set("filt2.res", 0.4);
    p.set("filt.routing", 0.0);
    p.set("env1.attack", 0.0);
    p.set("env1.decay", if open { 0.3 } else { 0.05 });
    p.set("env1.sustain", 0.0);
    p.set("env1.release", if open { 0.1 } else { 0.02 });
    p.set("voice.poly", 4.0);
    p.set("voice.velAmp", 0.7);
    p
}

/// Clap : [KV] bruit blanc, passe-bande ≈ 1140 Hz (Q ≈ 1,95), 4 rafales à ≈ 11 ms (LFO carré
/// à 91 Hz pendant 44 ms). Queue : CHOIX.
fn clap() -> Patch {
    let mut p = base("Clap 909", "Clap");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.95);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 1140.0);
    p.set("filt1.res", 0.35);
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.22);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.05);
    p.set("lfo1.sync", 0.0);
    p.set("lfo1.rate", 1000.0 / 11.0);
    p.set("lfo1.shape", 4.0);
    p.set("env3.attack", 0.0);
    p.set("env3.hold", 0.044);
    p.set("env3.decay", 0.0);
    p.set("env3.sustain", 0.0);
    p.mods.push(m(ModSrc::Lfo(0), "noise.level", -0.95, Some(ModSrc::Env(2))));
    p.set("voice.poly", 4.0);
    p.set("voice.velAmp", 0.6);
    p
}

/// Ligne 303 d'après [W] :
/// - scie ou carré ; filtre en échelle à diodes (Diode LP), sans suivi de clavier ;
/// - VCA : 4 ms de retard + 3 ms d'attaque, déclin fixe ≈ 3,5 s, fin de note 16 ms ;
/// - enveloppe du filtre (MEG) : attaque instantanée, déclin 200 ms – 2 s (bouton Decay =
///   Macro 2), fixé à 200 ms sur les accents (env3 sur les accents, env2 annulée) ;
/// - accent : + volume, + coupure via le circuit « Accent Sweep » (env4 à montée lente) ;
/// - coupure : bouton Cut Off (Macro 1) jusqu'à ≈ 2,5 kHz ;
/// - slide : glissement RC 100 kΩ × 0,22 µF (τ = 22 ms) sans redéclencher les enveloppes.
/// [MR] overdrive après la 303, puis delay. Résonance, Env Mod, réglage de la distorsion : CHOIX.
fn acid(name: &str, square: bool) -> Patch {
    let mut p = base(name, "Bass");
    p.set("A.wtpos", if square { 1.0 } else { 2.0 / 3.0 });
    p.set("A.level", 0.8);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 11.0);
    p.set("filt1.cutoff", 300.0);
    p.set("filt1.res", 0.72);
    p.set("filt1.kt", 0.0);
    // VCA [W]
    p.set("env1.delay", 0.004);
    p.set("env1.attack", 0.003);
    p.set("env1.decay", 3.5);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.016);
    p.set("env1.rcurve", 0.0);
    // MEG normal (env2) et MEG des accents (env3, 200 ms) [W]
    for e in ["env2", "env3"] {
        p.set(&format!("{e}.attack"), 0.0);
        p.set(&format!("{e}.decay"), 0.2);
        p.set(&format!("{e}.sustain"), 0.0);
        p.set(&format!("{e}.release"), 0.05);
    }
    // Accent Sweep (env4) : montée retardée par le condensateur [W] ; durées : CHOIX
    p.set("env4.attack", 0.06);
    p.set("env4.decay", 0.2);
    p.set("env4.sustain", 0.0);
    // Env Mod (CHOIX) : note normale → env2 ; accent → env3 à la place
    let env_mod = 0.25;
    p.mods.push(m(ModSrc::Env(1), "filt1.cutoff", env_mod, None));
    p.mods.push(m(ModSrc::Env(1), "filt1.cutoff", -env_mod, Some(ModSrc::Vel)));
    p.mods.push(m(ModSrc::Env(2), "filt1.cutoff", env_mod, Some(ModSrc::Vel)));
    p.mods.push(m(ModSrc::Env(3), "filt1.cutoff", 0.15, Some(ModSrc::Vel)));
    // Cut Off : 300 Hz → 2,5 kHz [W] ; Decay : 200 ms → 2 s [W] (paramètre en racine cubique)
    p.mods.push(m(ModSrc::Macro(0), "filt1.cutoff", (2500.0f32 / 300.0).log10() / 3.0, None));
    p.mods.push(m(ModSrc::Macro(1), "env2.decay", (2.0f32 / 16.0).cbrt() - (0.2f32 / 16.0).cbrt(), None));
    // slide : τ = 22 ms ; la Forge glisse avec τ = porta × 0,35
    p.set("voice.mono", 1.0);
    p.set("voice.legato", 1.0);
    p.set("voice.porta", 0.022 / 0.35);
    p.set("voice.portaMode", 1.0);
    p.set("voice.poly", 1.0);
    // accent : + volume [W] (écart normale / accent : CHOIX). Drive 0,3 : mesuré, au-delà la
    // distorsion écrase l'accent sous +2 dB (CHOIX).
    p.set("voice.velAmp", 0.5);
    fx(&mut p, FxType::Distortion, &[("mode", 11.0), ("drive", 0.3), ("fmode", 2.0), ("ftype", 0.0), ("ffreq", 8000.0), ("mix", 0.85), ("out", -5.0)]);
    p
}

/// Générateur pseudo-aléatoire déterministe (xorshift).
struct Rng(u32);
impl Rng {
    fn f(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// Ligne acid selon la méthode documentée [MR] : notes de la gamme, puis octave, silence,
/// slide et accent placés au hasard. Probabilités et graine : CHOIX.
fn ligne_acid(seed: u32, steps: usize, root: u8) -> Vec<Option<(u8, bool, bool)>> {
    let mut r = Rng(seed);
    (0..steps)
        .map(|_| {
            if r.f() < 0.2 {
                return None;
            }
            let deg = if r.f() < 0.4 { 0 } else { PHRYGIEN[(r.f() * 7.0) as usize % 7] };
            let oct = if r.f() < 0.25 { 12 } else { 0 };
            Some((root + deg + oct, r.f() < 0.3, r.f() < 0.2))
        })
        .collect()
}

fn note(start: i64, len: i64, key: u8, vel: f32) -> Note {
    Note { start, len, key, vel }
}

/// Grille 303 → notes : porte de 3,5/6 du pas ; slide = la porte reste ouverte jusque dans
/// la note suivante [W] (chevauchement : legato, glissement, pas de redéclenchement).
fn pattern_acid(steps: &[Option<(u8, bool, bool)>], bars: u32, name: &str) -> Pattern {
    let n = steps.len() as i64;
    let mut notes = Vec::new();
    for i in 0..bars as i64 * 16 {
        if let Some((k, acc, slide)) = steps[(i % n) as usize] {
            let next = steps[((i + 1) % n) as usize].is_some();
            let len = if slide && next { S16 + GATE / 2 } else { GATE };
            notes.push(note(i * S16, len, k, if acc { ACC } else { NRM }));
        }
    }
    Pattern { name: name.into(), bars, notes, ..Pattern::default() }
}

fn grille(bars: u32, name: &str, f: impl Fn(i64) -> Option<(u8, f32, i64)>) -> Pattern {
    let mut notes = Vec::new();
    for i in 0..bars as i64 * 16 {
        if let Some((k, v, len)) = f(i) {
            notes.push(note(i * S16, len, k, v));
        }
    }
    Pattern { name: name.into(), bars, notes, ..Pattern::default() }
}

fn clip(name: &str, bars: u32, lanes: &[(u8, &dyn Fn(f32) -> f32)]) -> AutoClip {
    let n = bars as usize * 16;
    AutoClip {
        name: name.into(),
        bars,
        lanes: lanes
            .iter()
            .map(|(mac, f)| AutoLane { target: AutoTarget::Macro(*mac), values: (0..n).map(|i| f(i as f32 / n as f32).clamp(0.0, 1.0)).collect() })
            .collect(),
    }
}

pub fn projet() -> Project {
    let mut pr = Project::default();
    pr.name = "Acid Tekno Sourcé".into();
    pr.bpm = 172.0; // [WK] « between 150 and 185 bpm » ; valeur : CHOIX
    pr.key = 5;
    pr.scale = 5;
    pr.master_limit = true;
    pr.master_ceiling_db = -1.0;
    pr.scenes.clear();

    let add = |pr: &mut Project, p: Patch| pr.new_track(false, &p.name.clone(), Some(p.to_file()));
    let kick_id = add(&mut pr, kick());
    let bas_id = add(&mut pr, basse());
    let hc_id = add(&mut pr, hat(false));
    let ho_id = add(&mut pr, hat(true));
    let clap_id = add(&mut pr, clap());
    let a1_id = add(&mut pr, acid("303 Scie", false));
    let a2_id = add(&mut pr, acid("303 Carré", true));
    let ix = |pr: &Project, id: u32| pr.track_index(id).unwrap();

    // kick : K---k---k---k--- [AF2][WK]
    let i = ix(&pr, kick_id);
    pr.tracks[i].patterns = vec![grille(1, "4/4", |s| if s % 4 == 0 { Some((F1, 1.0, S16 * 2)) } else { None })];
    pr.tracks[i].vol_db = 2.0; // niveau : CHOIX (le kick mène en tekno [WK])

    // basse : -BBB-BBB-BBB-BBB, une note tenue sur les 3 pas [AF2], sidechain [AF2] ; quantité : CHOIX
    let i = ix(&pr, bas_id);
    pr.tracks[i].patterns = vec![grille(1, "-BBB", |s| if s % 4 == 1 { Some((F1, 0.9, S16 * 3 - S16 / 8)) } else { None })];
    pr.tracks[i].sc_source = Some(kick_id);
    pr.tracks[i].sc_amount = 0.6;
    pr.tracks[i].sc_release = 0.08;
    pr.tracks[i].vol_db = -12.0;

    // charley fermé : doubles-croches, vélocité réduite sur temps et contretemps [AM] (ride, transposé)
    let i = ix(&pr, hc_id);
    pr.tracks[i].patterns = vec![grille(1, "16", |s| Some((60, if s % 2 == 0 { 0.45 } else { 0.8 }, S16 / 2)))];
    pr.tracks[i].vol_db = -6.0;
    // charley ouvert sur le contretemps [CM]
    let i = ix(&pr, ho_id);
    pr.tracks[i].patterns = vec![grille(1, "Contretemps", |s| if s % 4 == 2 { Some((60, 0.9, S16 * 2)) } else { None })];
    pr.tracks[i].vol_db = -5.0;
    // clap sur 2 et 4 [CM]
    let i = ix(&pr, clap_id);
    pr.tracks[i].patterns = vec![grille(1, "2 et 4", |s| if s % 8 == 4 { Some((60, 1.0, S16)) } else { None })];
    pr.tracks[i].vol_db = -10.0;
    pr.tracks[i].send_a = 0.15;

    // 303 n°1 : 16 pas [MR] ; 303 n°2 : 12 pas sur une mesure de 16 (3 contre 4) [MR]
    let i = ix(&pr, a1_id);
    pr.tracks[i].patterns = vec![pattern_acid(&ligne_acid(0x5EED_0303, 16, F2), 1, "16 pas")];
    pr.tracks[i].vol_db = -6.0;
    pr.tracks[i].send_b = 0.2; // [MR] delay ; quantité : CHOIX
    // potards tournés à la main : Cut Off (Macro 1) et Decay (Macro 2) ; courbes : CHOIX
    let ouv: &dyn Fn(f32) -> f32 = &|t| 0.1 + 0.8 * t * t;
    let dec0: &dyn Fn(f32) -> f32 = &|t| 0.1 * t;
    let vague: &dyn Fn(f32) -> f32 = &|t| 0.55 + 0.35 * (t * 2.0 * std::f32::consts::TAU).sin();
    let dec1: &dyn Fn(f32) -> f32 = &|t| 0.3 + 0.3 * (t * std::f32::consts::TAU).sin().abs();
    pr.tracks[i].autos = vec![clip("Ouverture", 16, &[(0, ouv), (1, dec0)]), clip("Vague", 16, &[(0, vague), (1, dec1)])];

    let i = ix(&pr, a2_id);
    pr.tracks[i].patterns = vec![pattern_acid(&ligne_acid(0x0909_1212, 12, F2 + 12), 3, "12 pas")];
    pr.tracks[i].vol_db = -10.0;
    pr.tracks[i].send_b = 0.35;
    let monte: &dyn Fn(f32) -> f32 = &|t| 0.2 + 0.6 * t;
    let dec2: &dyn Fn(f32) -> f32 = &|_| 0.15;
    pr.tracks[i].autos = vec![clip("Monte", 16, &[(0, monte), (1, dec2)])];

    // arrangement : CHOIX (aucune source fiable sur la structure d'un morceau tekno)
    let sc = |name: &str, bars: u32, slots: &[u32], autos: &[(u32, usize)]| Scene {
        name: name.into(),
        slots: slots.iter().map(|id| (*id, Some(0))).collect(),
        bars: Some(bars),
        repeats: 1,
        hold: false,
        autos: autos.iter().map(|(id, c)| (*id, Some(*c))).collect(),
        start: 0,
    };
    let rythme = [kick_id, bas_id, hc_id, ho_id, clap_id];
    let avec = |extra: &[u32]| -> Vec<u32> { rythme.iter().chain(extra.iter()).copied().collect() };
    pr.scenes = vec![
        sc("Intro", 8, &[kick_id, hc_id], &[]),
        sc("Roulement", 8, &rythme, &[]),
        sc("Acid", 16, &avec(&[a1_id]), &[(a1_id, 0)]),
        sc("Deux 303", 16, &avec(&[a1_id, a2_id]), &[(a1_id, 1), (a2_id, 0)]),
        sc("Break", 8, &[hc_id, a1_id, a2_id], &[(a1_id, 1), (a2_id, 0)]),
        sc("Final", 16, &avec(&[a1_id, a2_id]), &[(a1_id, 1), (a2_id, 0)]),
    ];
    pr
}

#[test]
#[ignore]
fn creer_projet_acid() {
    let dir = std::path::PathBuf::from(std::env::var("ACAFLY_ACID").expect("ACAFLY_ACID"));
    let p = projet();
    p.save(&dir).unwrap();
    let back = Project::load(&dir).unwrap();
    assert_eq!(back.tracks.len(), p.tracks.len());
    for t in &p.tracks {
        println!("{} : {:?}", t.name, t.patterns.iter().map(|q| q.notes.len()).collect::<Vec<_>>());
    }
    for (nom, l) in [("303 Scie", ligne_acid(0x5EED_0303, 16, F2)), ("303 Carré", ligne_acid(0x0909_1212, 12, F2 + 12))] {
        let g: Vec<String> = l.iter().map(|x| match x {
            None => "--".into(),
            Some((k, a, sl)) => format!("{}{}{}", k, if *a { "A" } else { "" }, if *sl { "~" } else { "" }),
        }).collect();
        println!("{nom} : {}", g.join(" "));
    }
    println!("projet écrit : {}", dir.display());
}

/// Contrôle : écart accent / normale (niveau, aigus) et glissement réel d'un slide.
#[test]
#[ignore]
fn mesure_accent_slide() {
    use crate::dsp::synth::{PreparedPatch, Synth};
    let sr = 48000.0f32;
    let rendu = |p: &Patch, notes: &[(usize, u8, f32, usize)], total: usize| {
        let mut s = Synth::new(sr, PreparedPatch::new(p.clone(), sr, true));
        s.set_macro_override(0, Some(0.4));
        let (mut l, mut r) = (vec![0.0f32; 32], vec![0.0f32; 32]);
        let mut out = Vec::new();
        while out.len() < total {
            let t = out.len();
            for &(on, k, v, off) in notes {
                if on >= t && on < t + 32 {
                    s.note_on(k, v);
                }
                if off >= t && off < t + 32 {
                    s.note_off(k);
                }
            }
            s.process(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
        out
    };
    let pas = (sr * 60.0 / 172.0 / 4.0) as usize;
    let porte = pas * 35 / 60;
    let sec = |mut p: Patch| {
        p.fx.clear();
        p
    };
    for (nom, p) in [("scie", acid("a", false)), ("carré", acid("b", true)), ("scie sans dist", sec(acid("a", false)))] {
        for (lab, v) in [("normale", NRM), ("accent", ACC)] {
            let x = rendu(&p, &[(0, 41, v, porte)], pas);
            let rms = (x.iter().map(|a| a * a).sum::<f32>() / x.len() as f32).sqrt();
            let n = 4096.min(x.len());
            let mut b: Vec<rustfft::num_complex::Complex32> = x[..n].iter().map(|a| rustfft::num_complex::Complex32::new(*a, 0.0)).collect();
            rustfft::FftPlanner::new().plan_fft_forward(n).process(&mut b);
            let hz = sr / n as f32;
            let haut: f32 = b[(1000.0 / hz) as usize..(3000.0 / hz) as usize].iter().map(|c| c.norm_sqr()).sum();
            println!("{nom} {lab} : RMS {:.1} dB, énergie 1–3 kHz {:.1} dB", 20.0 * rms.log10(), 10.0 * haut.log10());
        }
        // slide : Fa2 puis Do3 (+7 demi-tons) avec chevauchement, mesuré filtre et effets coupés
        let mut q = sec(p.clone());
        q.set("filt1.on", 0.0);
        let x = rendu(&q, &[(0, 41, NRM, pas + porte / 2), (pas, 48, NRM, pas + porte)], 2 * pas);
        let z: Vec<usize> = (1..x.len()).filter(|&i| x[i - 1] <= 0.0 && x[i] > 0.0).collect();
        let f = |t: usize| {
            let w: Vec<&usize> = z.iter().filter(|&&i| i >= t && i < t + 1200).collect();
            if w.len() < 2 { 0.0 } else { sr * (w.len() - 1) as f32 / (*w[w.len() - 1] - *w[0]) as f32 }
        };
        let ms = |m: f32| pas + (m * sr / 1000.0) as usize;
        println!("{nom} slide 87,3 → 130,8 Hz : avant {:.0} Hz, +10 ms {:.0}, +30 ms {:.0}, +60 ms {:.0}", f(pas - 2400), f(ms(10.0)), f(ms(30.0)), f(ms(60.0)));
    }
}
