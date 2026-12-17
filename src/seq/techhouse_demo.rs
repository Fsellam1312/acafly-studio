//! Projet de démonstration « Tech House 808 » : tous les sons sont conçus dans la Forge.
//! Chaque valeur vient d'une source lue, ou porte la mention « CHOIX » / « TRANSPOSÉ ».
//!
//! Sources :
//! [SN] Roland, TR-808 Service Notes (15 juin 1981) : tableau « typical and variable » des
//!      fréquences et déclins de chaque voix, et description des circuits (p. 5, 6 et 14)
//! [BD] Werner, Abel, Smith, « A Physically-Informed, Circuit-Bendable, Digital Model of the
//!      Roland TR-808 Bass Drum Circuit », DAFx-14
//! [CY] Werner, Abel, Smith, « The TR-808 Cymbal: a Physically-Informed, Circuit-Bendable,
//!      Digital Model », ICMC-SMC 2014
//! [KV] KVR, « Emulating the TR-909(808) clap » : passe-bande ≈ 1140 Hz, Q ≈ 1,95 (909)
//! [MR] MusicRadar (Sara Simms), « How to make a banging tech house groove », 2024
//! [AL] Attack Magazine, « Low End Theory: Exploring Eight Common Bassline Styles », 2015
//! [AC] Attack Magazine, Beat Dissected « Chugging Tech-House »
//! [AD] Attack Magazine, Beat Dissected « Deep Tech House »
//! [LM] Loopmasters, « How To Make A Tech House Beat & Bass Tutorial »
//! [PN] Attack Magazine, Passing Notes « Levelling Up Your Chord Stabs »
//! [CP] Attack Magazine (Bruce Aisher), « Cold Pads », 2013
//! [NS1] Computer Music / MusicRadar, « How to produce a basic white noise filter sweep », 2012
//! [NS2] Future Music / MusicRadar, « How to perfect your white noise sweeps », 2016
//! [GM] HTMEM, « Couple Of Guidelines On Mixing Electronic Music », 2011 (méthode : kick à 0 dB,
//!      clap puis charleys et percus « quelques dB sous le kick », cymbale « plusieurs dB plus bas »)
//! [NS3] Future Music / MusicRadar, « How to create custom sweeps and FX using noise », 2014
//!
//! `ACAFLY_TH=dossier cargo test --release creer_projet_techhouse -- --ignored --nocapture`

#![cfg(test)]

use super::model::*;
use crate::dsp::patch::{builtin_table, FxSlot, ModDst, ModRow, Patch, TableRef};
use crate::params::{pid, FxType, ModSrc};

const S16: i64 = PPQ / 4;
/// [SN] fréquence du kick 56 Hz (typique) ; [MR] accorder la tonalité sur le kick → La1 (55 Hz),
/// La mineur ([MR] « generally tech house is written in minor keys »).
const A1: u8 = 33;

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

/// Demi-tons de `f` par rapport à la note 60 (oscillateur sans suivi de clavier).
fn st(f: f64) -> f32 {
    (12.0 * (f / 261.6256).log2()) as f32
}

/// Résonance Forge pour un Q donné (SVF : k = 2 − 1,97 × res = 1/Q).
fn res_q(q: f32) -> f32 {
    (2.0 - 1.0 / q) / 1.97
}

/// Kick 808 : [BD] résonateur en T ponté excité par une impulsion → sinus amortie ;
/// pendant ≈ 6 ms la fréquence centrale monte de « plus d'une octave » ; [SN] 56 Hz,
/// déclin 50 / 300 / 800 ms. Hauteur de l'attaque (+14 demi-tons) et déclin (250 ms, [MR]
/// « short tail ») : CHOIX dans les plages données. Le « soupir » de hauteur [BD] n'est pas
/// reproduit (amplitude non chiffrée dans le texte).
fn kick() -> Patch {
    let mut p = base("Kick 808", "Kick");
    sinus(&mut p, 0);
    p.set("A.level", 1.0);
    p.set("A.route", 3.0);
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.25);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.02);
    p.set("env2.attack", 0.0);
    p.set("env2.hold", 0.006);
    p.set("env2.decay", 0.001);
    p.set("env2.sustain", 0.0);
    p.mods.push(m(ModSrc::Env(1), "A.coarse", 14.0 / 96.0, None));
    // Écoute 1 (Fayçal : « le kick ne tape pas assez, indiscernable ») : [BD] l'attaque du 808
    // est « clicky » ; [AD] kick doublé d'un sample de shaker « rentré » pour ajouter du
    // transitoire sans trop de claquant. Couche = shaker 808 [SN] (bruit, déclin 35 ms), passe-haut
    // 5 kHz comme le shaker (CHOIX) ; niveau de la couche : CHOIX.
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.0);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 2.0);
    p.set("filt1.cutoff", 5000.0);
    p.set("filt1.res", 0.0);
    p.set("env3.attack", 0.0);
    p.set("env3.decay", 0.035);
    p.set("env3.sustain", 0.0);
    p.mods.push(m(ModSrc::Env(2), "noise.level", 0.35, None));
    p.set("voice.mono", 1.0);
    p.set("voice.velAmp", 0.0);
    // Écoute 3 (Fayçal : « pas assez présent ») : [MR] « la compression ajoute du punch en gardant
    // le transitoire et en réduisant le sustain ; une attaque lente laisse passer le transitoire »
    // et « compression douce et saturation » sur les batteries ; [AD] kick compressé ≈ 4 dB de
    // réduction (crête du patch ≈ +2 dB → seuil −3 dB ≈ 4 dB de réduction). Seuil, ratio 4, attaque 10 ms, release 100 ms, drive : CHOIX.
    fx(&mut p, FxType::Comp, &[("threshold", -3.0), ("ratio", 4.0), ("attack", 10.0), ("release", 100.0), ("gain", 3.5)]);
    // saturation [MR] non reprise : le Soft clip de la Forge (x / (1 + |x|)) coupe ≈ 6 dB et écrase le kick.
    p
}

/// Caisse claire 808 : [SN] deux T pontés, fondamentale 238 Hz et harmonique 476 Hz, rapport
/// réglé par VR8, déclin 60 ms ; « snappy » = bruit blanc à enveloppe propre (VR9).
/// Rapport des deux tons, filtre et déclin du snappy : CHOIX.
fn caisse() -> Patch {
    let mut p = base("Caisse 808", "Snare");
    for (o, i, f) in [("A", 0usize, 238.0), ("B", 1, 476.0)] {
        sinus(&mut p, i);
        p.set(&format!("{o}.on"), 1.0);
        p.set(&format!("{o}.kt"), 0.0);
        p.set(&format!("{o}.coarse"), st(f));
        p.set(&format!("{o}.level"), 0.0);
        p.set(&format!("{o}.route"), 3.0);
        p.mods.push(m(ModSrc::Env(1), &format!("{o}.level"), 0.6, None));
    }
    p.set("env2.attack", 0.0);
    p.set("env2.decay", 0.06);
    p.set("env2.sustain", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.0);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 2.0);
    p.set("filt1.cutoff", 2000.0);
    p.set("filt1.res", 0.0);
    p.set("env3.attack", 0.0);
    p.set("env3.decay", 0.12);
    p.set("env3.sustain", 0.0);
    p.mods.push(m(ModSrc::Env(2), "noise.level", 0.5, None));
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.0);
    p.set("env1.sustain", 1.0);
    p.set("env1.release", 0.05);
    p.set("voice.poly", 4.0);
    p.set("voice.velAmp", 0.7);
    p
}

/// Clap 808 : [SN] bruit blanc → passe-bande (IC21) → VCA à enveloppe en dents de scie répétée
/// 3 fois (fenêtre de 30 ms → cycles de 10 ms), plus une queue (« reverb ») à déclin plus long ;
/// déclin 100 ms. Passe-bande : valeurs du 909 [KV] → TRANSPOSÉ. Part de la queue : CHOIX.
fn clap() -> Patch {
    let mut p = base("Clap 808", "Clap");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.25);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 1140.0);
    p.set("filt1.res", res_q(1.95));
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.1);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.03);
    p.set("lfo1.sync", 0.0);
    p.set("lfo1.rate", 100.0);
    p.set("lfo1.shape", 3.0);
    p.set("lfo1.mode", 0.0);
    p.set("env3.attack", 0.0);
    p.set("env3.hold", 0.03);
    p.set("env3.decay", 0.0);
    p.set("env3.sustain", 0.0);
    p.mods.push(m(ModSrc::Lfo(0), "noise.level", 0.7, Some(ModSrc::Env(2))));
    p.set("voice.poly", 4.0);
    p.set("voice.velAmp", 0.6);
    p
}

/// Maracas 808 (shaker) : [SN] bruit blanc découpé (Q65), filtre (Q68), déclin 25 / 35 ms.
/// Filtre du circuit non chiffré → passe-haut 5 kHz : CHOIX.
fn shaker() -> Patch {
    let mut p = base("Shaker 808", "Perc");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.9);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 2.0);
    p.set("filt1.cutoff", 5000.0);
    p.set("filt1.res", 0.0);
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.035);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.01);
    p.set("voice.poly", 4.0);
    p.set("voice.velAmp", 0.8);
    p
}

/// Charleys : écoute 3 (Fayçal : « font encore des notes ») → le banc de 6 oscillateurs carrés
/// est abandonné. [AD] pour le charley « n'importe quel son au caractère de bruit blanc analogique
/// convient » → bruit blanc, sans hauteur. Passe-bande 7100 Hz = bande haute du banc 808 [CY]
/// (TRANSPOSÉ). [SN] déclin fermé 50 ms, ouvert 450 ms ; le fermé coupe l'ouvert : déclin 450 ms,
/// la fin de note (release 30 ms) raccourcit le fermé et coupe l'ouvert à l'arrivée du fermé.
fn charleys() -> Patch {
    let mut p = base("Charleys bruit", "Hat");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.9);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 7100.0);
    p.set("filt1.res", 0.0);
    p.set("env1.attack", 0.0);
    p.set("env1.decay", 0.45);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.03);
    p.set("voice.mono", 1.0);
    p.set("voice.legato", 0.0);
    p.set("voice.velAmp", 0.0);
    p
}

/// Basse : [MR] dents de scie, release ≈ 150 ms, passe-bas à 300 Hz, grille en doubles-croches,
/// une ou deux notes, saturation légère, coupe sous 30 Hz, sidechain sur le kick ;
/// [AL] « off-beat bass » entre chaque kick, notes de longueur moyenne, attaque nette, l'ADSR
/// referme doucement le passe-bas, se prête au delay ; [LM] passe-bas modulé par une enveloppe
/// à déclin court, un peu de résonance et de drive. Quantités : CHOIX.
/// Écoute 3 (Fayçal : « pas assez ronde ») : [GM] deux couches jouant la même ligne, une
/// sous-basse sinus « avec beaucoup de grave » et un son plus mordant en scie transposé d'une
/// octave au-dessus. Osc. B = sinus à la fondamentale, en direct ; osc. A = scie +12 demi-tons
/// dans le passe-bas. Équilibre des deux couches : CHOIX.
fn basse() -> Patch {
    let mut p = base("Basse Off-beat", "Bass");
    p.set("A.wtpos", 2.0 / 3.0);
    p.set("A.level", 0.45);
    p.set("A.coarse", 12.0);
    sinus(&mut p, 1);
    p.set("B.on", 1.0);
    p.set("B.level", 0.9);
    p.set("B.route", 3.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 0.0);
    p.set("filt1.cutoff", 300.0);
    p.set("filt1.res", 0.3);
    // Écoute 1 (Fayçal : « trop overdrive ») : drive du filtre et distortion Tube retirés.
    p.set("filt1.drive", 0.0);
    p.set("filt1.kt", 0.0);
    p.set("env1.attack", 0.001);
    p.set("env1.decay", 0.0);
    p.set("env1.sustain", 1.0);
    p.set("env1.release", 0.15);
    p.set("env2.attack", 0.0);
    p.set("env2.decay", 0.1);
    p.set("env2.sustain", 0.0);
    // + 1 octave au début de la note (CHOIX), qui retombe vers 300 Hz
    p.mods.push(m(ModSrc::Env(1), "filt1.cutoff", 2f32.log10() / 3.0, None));
    p.set("voice.mono", 1.0);
    p.set("voice.velAmp", 0.3);
    p
}

/// Ride : [AC] « un son long et doux, sample ou slurper synthétisé à partir de bruit blanc »,
/// sur chaque temps sous le kick [AC][LM], presque subliminal, sidechain du kick pour qu'il
/// respire. Déclin 800 ms = valeur typique de la cymbale 808 [SN] ; passe-bande 7100 Hz = filtre
/// passe-bande n° 2 de la cymbale 808 [CY] → TRANSPOSÉ. Attaque 5 ms : CHOIX.
fn ride() -> Patch {
    let mut p = base("Ride bruit", "Perc");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.9);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 4.0);
    p.set("filt1.cutoff", 7100.0);
    p.set("filt1.res", 0.0);
    p.set("env1.attack", 0.005);
    p.set("env1.decay", 0.8);
    p.set("env1.sustain", 0.0);
    p.set("env1.release", 0.3);
    p.set("voice.poly", 2.0);
    p.set("voice.velAmp", 0.0);
    p
}

/// Nappe froide : [CP] sinus sur l'osc. 1, filtre désactivé (« filtrer un sinus ne change que son
/// volume »), attaque lente et release modéré, vibrato léger qui s'installe lentement (Delay +
/// Attack du LFO), Unison (doublé par une copie désaccordée), Chorus après le synthé, delay avec
/// feedback calé au tempo plutôt que de la réverbe, graves retirés dans le delay.
/// Non repris : panoramique automatique (« peut être laissé de côté » [CP]) et les étapes que je
/// n'ai pas pu lire (2e oscillateur, distorsion, phaser). Valeurs chiffrées : CHOIX.
fn nappe() -> Patch {
    let mut p = base("Nappe froide", "Pad");
    sinus(&mut p, 0);
    p.set("A.level", 0.7);
    p.set("A.route", 3.0);
    p.set("A.uni", 2.0);
    p.set("A.detune", 0.15);
    p.set("env1.attack", 1.0);
    p.set("env1.decay", 0.0);
    p.set("env1.sustain", 1.0);
    p.set("env1.release", 1.5);
    p.set("lfo1.sync", 0.0);
    p.set("lfo1.rate", 5.0);
    p.set("lfo1.shape", 0.0);
    p.set("lfo1.mode", 0.0);
    p.set("lfo1.delay", 1.0);
    p.set("lfo1.rise", 2.0);
    // vibrato ± 0,15 demi-ton (1 demi-ton = 1/96)
    p.mods.push(ModRow { bipolar: true, ..m(ModSrc::Lfo(0), "A.coarse", 0.15 / 96.0, None) });
    p.set("voice.poly", 8.0);
    p.set("voice.velAmp", 0.0);
    fx(&mut p, FxType::Chorus, &[("mix", 0.4)]);
    // sync index 10 = croche pointée
    fx(&mut p, FxType::Delay, &[("mode", 0.0), ("sync", 10.0), ("feedback", 0.35), ("hpf", 400.0), ("mix", 0.25)]);
    p
}

/// Sweep de bruit blanc : [NS1] bruit blanc filtré, pour les transitions et les breaks ;
/// [NS2] un seul oscillateur de bruit, passe-bas qui s'ouvre pendant la note, le son monte en
/// volume comme une cymbale inversée, longue réverbe ; [NS3] passe-bas, résonance « à peu près à
/// moitié », envoi vers un delay ping-pong. Durée (4 mesures = 7,68 s à 125 BPM) et plage du
/// filtre (200 Hz → 12 kHz) : CHOIX.
fn sweep() -> Patch {
    let mut p = base("Sweep bruit", "FX");
    p.set("A.on", 0.0);
    p.set("noise.on", 1.0);
    p.set("noise.type", 0.0);
    p.set("noise.level", 0.9);
    p.set("noise.route", 0.0);
    p.set("filt1.on", 1.0);
    p.set("filt1.type", 0.0);
    p.set("filt1.cutoff", 200.0);
    p.set("filt1.res", 0.5);
    p.set("env1.attack", 7.68);
    p.set("env1.decay", 0.0);
    p.set("env1.sustain", 1.0);
    p.set("env1.release", 0.05);
    p.set("env2.attack", 7.68);
    p.set("env2.decay", 0.0);
    p.set("env2.sustain", 1.0);
    p.mods.push(m(ModSrc::Env(1), "filt1.cutoff", (12000f32 / 200.0).log10() / 3.0, None));
    p.set("voice.mono", 1.0);
    p.set("voice.velAmp", 0.0);
    p
}

/// [PN] Attack, « Levelling Up Your Chord Stabs » : Cm7 ×2, Gm7 ×2, Cm7 ×2, Gm7, Em7 (1 accord par
/// mesure ; « un accord différent à la 8e mesure »). Accords tenus, voicings sans fondamentale
/// (la basse joue les fondamentales) : Cm7 = Mi♭ Sol Si♭ ; Gm7 3e renversement = Fa, tierce
/// mineure, Ré (l'article écrit « G# » mais l'appelle « tierce mineure » : Si♭) ; Em7 = Sol Si Ré.
/// TRANSPOSÉ de Do mineur en La mineur (−3 demi-tons) : Am7, Em7, C#m7. Octave : CHOIX.
/// Renvoie (fondamentale de basse, notes de la nappe) pour chacune des 8 mesures.
fn progression() -> [(u8, [u8; 3]); 8] {
    let am = (A1, [60, 64, 67]); // Do Mi Sol
    let em = (28, [62, 67, 71]); // Ré Sol Si ; basse Mi1 (CHOIX d'octave : la plus proche de La1)
    let csm = (37, [64, 68, 71]); // Mi Sol# Si ; basse Do#2
    [am, am, em, em, am, am, em, csm]
}

fn note(start: i64, len: i64, key: u8, vel: f32) -> Note {
    Note { start, len, key, vel }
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

/// Charleys : [LM] fermé sur les 1re, 2e et 4e doubles-croches de chaque temps, ouvert sur la 3e
/// (contretemps). L'ouvert dure jusqu'au fermé suivant, décalé d'un quart de pas par le swing.
fn motif_charleys() -> Pattern {
    grille(1, "Fermé 1-2-4 / ouvert 3", |s| if s % 4 == 2 { Some((60, 1.0, S16 + S16 / 4)) } else { Some((60, 1.0, S16 / 6)) })
}

pub fn projet() -> Project {
    let mut pr = Project::default();
    pr.name = "Tech House 808".into();
    // [AC] 122–128 BPM, swing 60–75 % ; [AD] 125–130 BPM, swing 60–65 %. Plages communes :
    // 125–128 BPM et 60–65 % → 125 BPM et 62,5 % (CHOIX dans la plage commune). La Forge décale
    // la double-croche paire de swing × pas/3 ; 62,5 % = décalage d'un quart de pas → 0,75.
    pr.bpm = 125.0;
    pr.swing = 0.75;
    pr.swing8 = false;
    pr.key = 9;
    pr.scale = 2;
    pr.master_limit = true;
    pr.master_ceiling_db = -1.0;
    pr.scenes.clear();

    let add = |pr: &mut Project, p: Patch| pr.new_track(false, &p.name.clone(), Some(p.to_file()));
    let kick_id = add(&mut pr, kick());
    let bas_id = add(&mut pr, basse());
    let h_id = add(&mut pr, charleys());
    let clap_id = add(&mut pr, clap());
    let sn_id = add(&mut pr, caisse());
    let sh_id = add(&mut pr, shaker());
    let ride_id = add(&mut pr, ride());
    let nap_id = add(&mut pr, nappe());
    let sw_id = add(&mut pr, sweep());
    let ix = |pr: &Project, id: u32| pr.track_index(id).unwrap();

    // kick sur chaque noire [MR][AC][AD][LM]
    let i = ix(&pr, kick_id);
    pr.tracks[i].patterns = vec![grille(1, "4/4", |s| if s % 4 == 0 { Some((A1, 1.0, S16 * 2)) } else { None })];
    // écoute 1 : kick +3 dB par rapport au reste (après la baisse générale de 5 dB) : CHOIX
    pr.tracks[i].vol_db = -3.0; // [GM] kick = référence dominante ; crête ≈ −3 dBFS après compression

    // basse entre chaque kick [AL] ; elle joue la fondamentale de chaque accord [PN] ;
    // durée d'une double-croche : CHOIX
    let prog = progression();
    let i = ix(&pr, bas_id);
    pr.tracks[i].patterns =
        vec![grille(8, "Off-beat", move |s| if s % 4 == 2 { Some((prog[(s / 16) as usize].0, 1.0, S16)) } else { None })];
    pr.tracks[i].sc_source = Some(kick_id);
    pr.tracks[i].sc_amount = 0.8; // écoute 1 : 0,6 → 0,8 pour dégager le kick (CHOIX)
    pr.tracks[i].sc_release = 0.1;
    pr.tracks[i].add_insert(FxType::TrackHp, &[("freq", 30.0)]);
    pr.tracks[i].send_b = 0.08;
    pr.tracks[i].vol_db = -5.5; // crête 4 dB sous le kick (CHOIX)

    for id in [h_id] {
        let i = ix(&pr, id);
        pr.tracks[i].patterns = vec![motif_charleys()];
        // écoute 1 : sans le passe-haut 10,5 kHz les charleys sortent 7 dB plus fort → −12
        pr.tracks[i].vol_db = -8.5; // [GM] quelques dB sous le kick : crête ≈ −12
        // [MR] réverbe de pièce moyenne sur les charleys ; dosage : CHOIX
        pr.tracks[i].send_a = 0.1;
    }

    // clap sur 2 et 4 [MR][AC][AD][LM] ; [LM] ghost clap 6 dB plus bas sur la double-croche qui
    // suit le dernier clap de la séquence de 2 mesures (pas 29). Gain = 1 − velAmp·(1 − vél) ;
    // velAmp 0,6 → vél 1/6 donne 0,5 (−6 dB).
    let i = ix(&pr, clap_id);
    pr.tracks[i].patterns = vec![grille(2, "2 et 4 + ghost", |s| match s {
        _ if s % 8 == 4 => Some((60, 1.0, S16)),
        29 => Some((60, 1.0 / 6.0, S16)),
        _ => None,
    })];
    pr.tracks[i].vol_db = 5.5; // [GM] clap 3 dB sous le kick : crête ≈ −8
    pr.tracks[i].send_a = 0.12;

    // caisse : sur 2 et 4 avec le clap [AD], plus un coup juste avant les 3e et 7e kicks sur deux
    // mesures [AC] (le swing le pousse hors de la grille) ; vélocités : CHOIX
    let i = ix(&pr, sn_id);
    pr.tracks[i].patterns = vec![grille(2, "2-4 + avant 3e et 7e kick", |s| match s {
        4 | 12 | 20 | 28 => Some((60, 0.8, S16)),
        7 | 23 => Some((60, 0.5, S16)),
        _ => None,
    })];
    pr.tracks[i].vol_db = -8.0; // sous le clap : crête ≈ −11 (CHOIX)
    pr.tracks[i].add_insert(FxType::TrackHp, &[("freq", 120.0)]); // [AD] coupe sous 120 Hz sur caisse et clap

    // shaker en doubles-croches à vélocités variées [AD] ; valeurs : CHOIX
    let i = ix(&pr, sh_id);
    let vel = [0.55, 0.75, 1.0, 0.7];
    pr.tracks[i].patterns = vec![grille(1, "16", move |s| Some((60, vel[(s % 4) as usize], S16 / 2)))];
    pr.tracks[i].vol_db = -12.5; // [AD] « au fond du mix » : crête ≈ −16
    pr.tracks[i].pan = 0.2;

    let i = ix(&pr, clap_id);
    pr.tracks[i].add_insert(FxType::TrackHp, &[("freq", 120.0)]);

    // ride sur chaque temps [AC][LM], bas dans le mix + sidechain du kick [AC] ; dosages : CHOIX
    let i = ix(&pr, ride_id);
    pr.tracks[i].patterns = vec![grille(1, "Temps", |s| if s % 4 == 0 { Some((60, 1.0, S16 * 3)) } else { None })];
    pr.tracks[i].vol_db = -15.0; // [AC] « presque subliminal », [GM] cymbale plusieurs dB plus bas : crête ≈ −22
    pr.tracks[i].pan = -0.15;
    pr.tracks[i].sc_source = Some(kick_id);
    pr.tracks[i].sc_amount = 0.5;
    pr.tracks[i].sc_release = 0.2;

    // nappe : accords tenus une mesure chacun [PN] ; volume : CHOIX
    let i = ix(&pr, nap_id);
    let mut notes = Vec::new();
    for (b, (_, acc)) in prog.iter().enumerate() {
        for k in acc {
            notes.push(note(b as i64 * 16 * S16, 16 * S16, *k, 1.0));
        }
    }
    pr.tracks[i].patterns = vec![Pattern { name: "Am7 Am7 Em7 Em7 Am7 Am7 Em7 C#m7".into(), bars: 8, notes, ..Pattern::default() }];
    pr.tracks[i].vol_db = -16.0;
    pr.tracks[i].add_insert(FxType::TrackHp, &[("freq", 150.0)]); // [CP] graves retirés pour ne pas encombrer (fréquence : CHOIX)

    // sweep : une note de 4 mesures qui finit sur l'arrivée du drop [NS1] ; réverbe longue [NS2]
    // et delay ping-pong [NS3] par les envois ; dosages : CHOIX
    let i = ix(&pr, sw_id);
    pr.tracks[i].patterns = vec![Pattern { name: "Montée 4 mesures".into(), bars: 8, notes: vec![note(4 * 16 * S16, 4 * 16 * S16, 60, 1.0)], ..Pattern::default() }];
    pr.tracks[i].vol_db = -9.0; // crête ≈ −12 en fin de montée (CHOIX)
    pr.tracks[i].send_a = 0.3;
    pr.tracks[i].send_b = 0.2;

    // volumes : CHOIX (crêtes visées sous le kick : clap −6 dB, caisse −10, charleys −12,
    // shaker −16), à valider à l'écoute
    // scènes d'écoute : CHOIX
    let sc = |name: &str, bars: u32, slots: &[u32]| Scene {
        name: name.into(),
        slots: slots.iter().map(|id| (*id, Some(0))).collect(),
        bars: Some(bars),
        repeats: 1,
        hold: false,
        autos: Vec::new(),
        start: 0,
    };
    // écoute 1 : la somme des pistes crêtait à +3,7 dB, le limiteur master écrasait ≈ 5 dB
    // (entendu comme de la saturation) → tout le mix descend de 5 dB, le limiteur reste en garde.
    for t in pr.tracks.iter_mut() {
        t.vol_db -= 5.0;
    }
    let batterie = [kick_id, h_id, clap_id, sn_id, sh_id, ride_id];
    let mut tout = batterie.to_vec();
    tout.push(bas_id);
    let mut drop = tout.clone();
    drop.push(nap_id);
    // break : sweep pour la transition [NS1] ; contenu et ordre des scènes : CHOIX
    pr.scenes = vec![
        sc("Batterie", 8, &batterie),
        sc("Kick + basse", 8, &[kick_id, bas_id]),
        sc("Batterie + basse", 16, &tout),
        sc("Break", 8, &[h_id, sh_id, nap_id, sw_id]),
        sc("Drop", 16, &drop),
    ];
    pr
}

#[test]
#[ignore]
fn creer_projet_techhouse() {
    let dir = std::path::PathBuf::from(std::env::var("ACAFLY_TH").expect("ACAFLY_TH"));
    let p = projet();
    p.save(&dir).unwrap();
    let back = Project::load(&dir).unwrap();
    assert_eq!(back.tracks.len(), p.tracks.len());
    println!("projet écrit : {}", dir.display());
}
