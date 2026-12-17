//! Modèle de projet Grid : pistes (kit / synthé), patterns, scènes, automation, mixer.
//! Sérialisé en JSON versionné ; un projet est un dossier autonome.

use crate::dsp::patch::{FxSlotFile, PatchFile, TableRef};
use crate::params::{Curve, FxType, ParamDef};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const PPQ: i64 = 960;
pub const BAR: i64 = PPQ * 4;
pub const PADS: usize = 8;
pub const MAX_TRACKS: usize = 16;
pub const MAX_PATTERNS: usize = 64;
pub const MAX_SCENES: usize = 64;
pub const AUTO_STEPS_PER_BAR: usize = 16;

pub const SCALES: &[(&str, &[u8])] = &[
    ("Chromatique", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
    ("Majeur", &[0, 2, 4, 5, 7, 9, 11]),
    ("Mineur", &[0, 2, 3, 5, 7, 8, 10]),
    ("Mineur harmonique", &[0, 2, 3, 5, 7, 8, 11]),
    ("Dorien", &[0, 2, 3, 5, 7, 9, 10]),
    ("Phrygien", &[0, 1, 3, 5, 7, 8, 10]),
    ("Lydien", &[0, 2, 4, 6, 7, 9, 11]),
    ("Mixolydien", &[0, 2, 4, 5, 7, 9, 10]),
    ("Penta majeure", &[0, 2, 4, 7, 9]),
    ("Penta mineure", &[0, 3, 5, 7, 10]),
    ("Blues", &[0, 3, 5, 6, 7, 10]),
];
pub const KEYS: &[&str] = &["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

pub fn in_scale(key: u8, scale: usize, note: i32) -> bool {
    let s = SCALES.get(scale).map(|s| s.1).unwrap_or(SCALES[0].1);
    s.contains(&(((note - key as i32).rem_euclid(12)) as u8))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub start: i64,
    pub len: i64,
    pub key: u8,
    pub vel: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AutoTarget {
    Volume,
    Pan,
    Filter,
    SendA,
    SendB,
    Macro(u8),
    /// ancien insert fixe (converti à l'ouverture en `Insert`)
    Fx(FxParam),
    Duck,
    /// réglage d'un effet de la chaîne de la piste : (id de l'effet, rang du réglage)
    Insert(u32, u8),
}
impl AutoTarget {
    /// Cibles automatisables d'une piste (dont les réglages continus de sa chaîne d'effets).
    pub fn all_for(t: &Track) -> Vec<AutoTarget> {
        let mut v = vec![AutoTarget::Volume, AutoTarget::Pan, AutoTarget::Filter, AutoTarget::SendA, AutoTarget::SendB];
        for w in &t.inserts {
            for (i, d) in w.0.kind.params().iter().enumerate() {
                if !d.is_discrete() {
                    v.push(AutoTarget::Insert(w.0.id, i as u8));
                }
            }
        }
        v.push(AutoTarget::Duck);
        for i in 0..8 {
            v.push(AutoTarget::Macro(i));
        }
        v
    }
    pub fn label(&self) -> String {
        match self {
            AutoTarget::Volume => "Volume".into(),
            AutoTarget::Pan => "Pan".into(),
            AutoTarget::Filter => "Filtre DJ (LP↔HP)".into(),
            AutoTarget::SendA => "Send A (reverb)".into(),
            AutoTarget::SendB => "Send B (delay)".into(),
            AutoTarget::Macro(i) => format!("Macro {}", i + 1),
            AutoTarget::Fx(p) => format!("{} · {}", p.unit().label(), p.def().label),
            AutoTarget::Duck => "Ducker · Quantité".into(),
            AutoTarget::Insert(id, i) => format!("Effet {id} · réglage {}", i + 1),
        }
    }
    /// Libellé avec le nom de l'effet de la piste.
    pub fn label_for(&self, t: &Track) -> String {
        match self {
            AutoTarget::Insert(id, i) => match t.insert_def(*id, *i as usize) {
                Some((k, d)) => format!("{} · {}", k.label(), d.label),
                None => self.label(),
            },
            _ => self.label(),
        }
    }
    /// Libellé court (en-tête de la colonne d'automation).
    pub fn short_for(&self, t: &Track) -> String {
        match self {
            AutoTarget::Insert(id, i) => t.insert_def(*id, *i as usize).map(|(_, d)| d.label.to_string()).unwrap_or_else(|| "Effet".into()),
            AutoTarget::Fx(p) => p.def().label.to_string(),
            AutoTarget::Volume => "Vol".into(),
            AutoTarget::Pan => "Pan".into(),
            AutoTarget::Filter => "Filtre".into(),
            AutoTarget::SendA => "Send A".into(),
            AutoTarget::SendB => "Send B".into(),
            AutoTarget::Macro(i) => format!("M{}", i + 1),
            AutoTarget::Duck => "Duck".into(),
        }
    }
}

// ---------- effets d'insert par piste (chaîne fixe, à la Auxy) ----------

/// Effets d'une piste, dans l'ordre de la chaîne. Valeurs en unités réelles.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackFx {
    pub dist: bool,
    pub dist_type: u8,
    pub dist_drive: f32,
    pub dist_mix: f32,
    pub crush: bool,
    pub crush_bits: f32,
    pub crush_rate: f32,
    pub hp: bool,
    pub hp_freq: f32,
    pub hp_res: f32,
    pub lp: bool,
    pub lp_freq: f32,
    pub lp_res: f32,
    pub eq: bool,
    pub eq_low: f32,
    pub eq_mid: f32,
    pub eq_high: f32,
    pub chorus: bool,
    pub chorus_rate: f32,
    pub chorus_depth: f32,
    pub chorus_mix: f32,
    pub comp: bool,
    pub comp_amount: f32,
}
impl Default for TrackFx {
    fn default() -> Self {
        let mut f = TrackFx {
            dist: false,
            dist_type: 0,
            dist_drive: 0.0,
            dist_mix: 0.0,
            crush: false,
            crush_bits: 0.0,
            crush_rate: 0.0,
            hp: false,
            hp_freq: 0.0,
            hp_res: 0.0,
            lp: false,
            lp_freq: 0.0,
            lp_res: 0.0,
            eq: false,
            eq_low: 0.0,
            eq_mid: 0.0,
            eq_high: 0.0,
            chorus: false,
            chorus_rate: 0.0,
            chorus_depth: 0.0,
            chorus_mix: 0.0,
            comp: false,
            comp_amount: 0.0,
        };
        for p in FxParam::ALL {
            p.set(&mut f, p.def().def);
        }
        f
    }
}

pub const DIST_TYPES: &[&str] = &["Douce", "Tube", "Dure", "Fold"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FxUnit {
    Dist,
    Crush,
    Hp,
    Lp,
    Eq,
    Chorus,
    Comp,
}
impl FxUnit {
    pub const ALL: [FxUnit; 7] = [FxUnit::Dist, FxUnit::Crush, FxUnit::Hp, FxUnit::Lp, FxUnit::Eq, FxUnit::Chorus, FxUnit::Comp];
    pub fn label(&self) -> &'static str {
        match self {
            FxUnit::Dist => "Dist",
            FxUnit::Crush => "Bitcrush",
            FxUnit::Hp => "Passe-haut",
            FxUnit::Lp => "Passe-bas",
            FxUnit::Eq => "EQ",
            FxUnit::Chorus => "Chorus",
            FxUnit::Comp => "Comp",
        }
    }
    pub fn on(&self, f: &TrackFx) -> bool {
        match self {
            FxUnit::Dist => f.dist,
            FxUnit::Crush => f.crush,
            FxUnit::Hp => f.hp,
            FxUnit::Lp => f.lp,
            FxUnit::Eq => f.eq,
            FxUnit::Chorus => f.chorus,
            FxUnit::Comp => f.comp,
        }
    }
    pub fn on_mut<'a>(&self, f: &'a mut TrackFx) -> &'a mut bool {
        match self {
            FxUnit::Dist => &mut f.dist,
            FxUnit::Crush => &mut f.crush,
            FxUnit::Hp => &mut f.hp,
            FxUnit::Lp => &mut f.lp,
            FxUnit::Eq => &mut f.eq,
            FxUnit::Chorus => &mut f.chorus,
            FxUnit::Comp => &mut f.comp,
        }
    }
    pub fn params(&self) -> impl Iterator<Item = FxParam> + '_ {
        FxParam::ALL.into_iter().filter(move |p| p.unit() == *self)
    }
    /// Effet simple de piste équivalent.
    pub fn fx_type(&self) -> FxType {
        match self {
            FxUnit::Dist => FxType::TrackDist,
            FxUnit::Crush => FxType::TrackCrush,
            FxUnit::Hp => FxType::TrackHp,
            FxUnit::Lp => FxType::TrackLp,
            FxUnit::Eq => FxType::TrackEq,
            FxUnit::Chorus => FxType::TrackChorus,
            FxUnit::Comp => FxType::TrackComp,
        }
    }
}

/// Paramètre automatisable d'un effet de piste. Sérialisé par nom : l'ordre peut changer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxParam {
    DistDrive,
    DistMix,
    CrushBits,
    CrushRate,
    HpFreq,
    HpRes,
    LpFreq,
    LpRes,
    EqLow,
    EqMid,
    EqHigh,
    ChorusRate,
    ChorusDepth,
    ChorusMix,
    CompAmount,
}
impl FxParam {
    pub const ALL: [FxParam; 15] = [
        FxParam::DistDrive, FxParam::DistMix, FxParam::CrushBits, FxParam::CrushRate, FxParam::HpFreq, FxParam::HpRes, FxParam::LpFreq, FxParam::LpRes,
        FxParam::EqLow, FxParam::EqMid, FxParam::EqHigh, FxParam::ChorusRate, FxParam::ChorusDepth, FxParam::ChorusMix, FxParam::CompAmount,
    ];
    pub fn unit(&self) -> FxUnit {
        use FxParam::*;
        match self {
            DistDrive | DistMix => FxUnit::Dist,
            CrushBits | CrushRate => FxUnit::Crush,
            HpFreq | HpRes => FxUnit::Hp,
            LpFreq | LpRes => FxUnit::Lp,
            EqLow | EqMid | EqHigh => FxUnit::Eq,
            ChorusRate | ChorusDepth | ChorusMix => FxUnit::Chorus,
            CompAmount => FxUnit::Comp,
        }
    }
    /// Rang du réglage dans l'effet simple équivalent (`FxUnit::fx_type`).
    pub fn slot_index(&self) -> usize {
        let i = self.unit().params().position(|p| p == *self).unwrap_or(0);
        // la Saturation a un réglage « type » en tête
        if self.unit() == FxUnit::Dist { i + 1 } else { i }
    }
    /// Plage, courbe et unité (une seule table pour knobs, automation et moteur).
    pub fn def(&self) -> &'static ParamDef {
        &FX_PARAM_DEFS[*self as usize]
    }
    pub fn get(&self, f: &TrackFx) -> f32 {
        use FxParam::*;
        match self {
            DistDrive => f.dist_drive,
            DistMix => f.dist_mix,
            CrushBits => f.crush_bits,
            CrushRate => f.crush_rate,
            HpFreq => f.hp_freq,
            HpRes => f.hp_res,
            LpFreq => f.lp_freq,
            LpRes => f.lp_res,
            EqLow => f.eq_low,
            EqMid => f.eq_mid,
            EqHigh => f.eq_high,
            ChorusRate => f.chorus_rate,
            ChorusDepth => f.chorus_depth,
            ChorusMix => f.chorus_mix,
            CompAmount => f.comp_amount,
        }
    }
    pub fn set(&self, f: &mut TrackFx, v: f32) {
        use FxParam::*;
        let v = self.def().clamp(v);
        match self {
            DistDrive => f.dist_drive = v,
            DistMix => f.dist_mix = v,
            CrushBits => f.crush_bits = v,
            CrushRate => f.crush_rate = v,
            HpFreq => f.hp_freq = v,
            HpRes => f.hp_res = v,
            LpFreq => f.lp_freq = v,
            LpRes => f.lp_res = v,
            EqLow => f.eq_low = v,
            EqMid => f.eq_mid = v,
            EqHigh => f.eq_high = v,
            ChorusRate => f.chorus_rate = v,
            ChorusDepth => f.chorus_depth = v,
            ChorusMix => f.chorus_mix = v,
            CompAmount => f.comp_amount = v,
        }
    }
}

static FX_PARAM_DEFS: LazyLock<Vec<ParamDef>> = LazyLock::new(|| {
    use Curve::*;
    let d = |label, min, max, def, curve, unit| ParamDef { id: String::new(), label, min, max, def, curve, options: &[], unit };
    let v = vec![
        d("Drive", 0.0, 1.0, 0.35, Lin, ""),
        d("Mix", 0.0, 1.0, 1.0, Lin, ""),
        d("Bits", 2.0, 16.0, 8.0, Int, ""),
        d("Réduction", 0.0, 1.0, 0.3, Lin, ""),
        d("Fréq", 20.0, 8000.0, 200.0, Log, "Hz"),
        d("Réso", 0.0, 1.0, 0.2, Lin, ""),
        d("Fréq", 60.0, 20000.0, 3000.0, Log, "Hz"),
        d("Réso", 0.0, 1.0, 0.2, Lin, ""),
        d("Graves", -12.0, 12.0, 0.0, Lin, "dB"),
        d("Médiums", -12.0, 12.0, 0.0, Lin, "dB"),
        d("Aigus", -12.0, 12.0, 0.0, Lin, "dB"),
        d("Vitesse", 0.05, 5.0, 0.6, Log, "Hz"),
        d("Profondeur", 0.0, 1.0, 0.5, Lin, ""),
        d("Mix", 0.0, 1.0, 0.5, Lin, ""),
        d("Quantité", 0.0, 1.0, 0.5, Lin, ""),
    ];
    debug_assert_eq!(v.len(), FxParam::ALL.len());
    v
});

/// Ancien bouton « Filtre » (−1 passe-bas … +1 passe-haut) → passe-bas ou passe-haut.
pub fn migrate_filter(t: &mut Track) {
    let f = t.filter;
    if f < -0.01 {
        t.fx.lp = true;
        t.fx.lp_freq = 20000.0 * (60.0f32 / 20000.0).powf(-f);
        t.fx.lp_res = 0.15;
    } else if f > 0.01 {
        t.fx.hp = true;
        t.fx.hp_freq = 20.0 * (8000.0f32 / 20.0).powf(f);
        t.fx.hp_res = 0.15;
    }
    t.filter = 0.0;
}

/// Anciens inserts fixes → chaîne d'effets : chaque effet allumé (ou automatisé) devient un
/// effet simple, dans l'ordre de l'ancienne chaîne ; les lanes `Fx` deviennent des lanes `Insert`.
/// Rendu identique (mêmes traitements, même ordre).
pub fn migrate_inserts(t: &mut Track) {
    let automated = |u: FxUnit, t: &Track| t.autos.iter().any(|c| c.lanes.iter().any(|l| matches!(l.target, AutoTarget::Fx(p) if p.unit() == u)));
    let used: Vec<FxUnit> = FxUnit::ALL.into_iter().filter(|u| u.on(&t.fx) || automated(*u, t)).collect();
    if !used.is_empty() && t.inserts.is_empty() {
        let mut ids = Vec::new();
        for u in &used {
            let id = t.next_insert_id();
            let kind = u.fx_type();
            let mut p = std::collections::BTreeMap::new();
            if *u == FxUnit::Dist {
                p.insert("type".to_string(), t.fx.dist_type.min(3) as f32);
            }
            for fp in u.params() {
                p.insert(kind.params()[fp.slot_index()].id.clone(), fp.get(&t.fx));
            }
            t.inserts.push(FxSlotFileWrap(FxSlotFile { id, kind, on: u.on(&t.fx), p, key: None }));
            ids.push((*u, id));
        }
        for c in t.autos.iter_mut() {
            for l in c.lanes.iter_mut() {
                if let AutoTarget::Fx(fp) = l.target {
                    if let Some((_, id)) = ids.iter().find(|(u, _)| *u == fp.unit()) {
                        // l'ancienne lane normalisait sur la même plage : valeurs inchangées
                        l.target = AutoTarget::Insert(*id, fp.slot_index() as u8);
                    }
                }
            }
        }
    }
    t.fx = TrackFx::default();
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AutoLane {
    pub target: AutoTarget,
    /// une valeur 0..1 par double-croche
    pub values: Vec<f32>,
}
impl AutoLane {
    /// Valeur au tick `t` (interpolée entre les doubles-croches, en boucle).
    pub fn value_at(&self, t: f64) -> f32 {
        if self.values.is_empty() {
            return 0.0;
        }
        let x = t.max(0.0) / (BAR as f64 / AUTO_STEPS_PER_BAR as f64);
        let i0 = x.floor() as usize % self.values.len();
        let i1 = (i0 + 1) % self.values.len();
        let fr = (x - x.floor()) as f32;
        self.values[i0] + (self.values[i1] - self.values[i0]) * fr
    }
}

/// Clip d'automation : des lanes sur une longueur propre, activé par scène indépendamment des notes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoClip {
    pub name: String,
    pub bars: u32,
    pub lanes: Vec<AutoLane>,
}
impl Default for AutoClip {
    fn default() -> Self {
        AutoClip { name: String::new(), bars: 1, lanes: Vec::new() }
    }
}
impl AutoClip {
    pub fn len_ticks(&self) -> i64 {
        self.bars.max(1) as i64 * BAR
    }
    pub fn lane(&self, t: AutoTarget) -> Option<&AutoLane> {
        self.lanes.iter().find(|l| l.target == t)
    }
    /// Change la longueur : en allongeant, le contenu est recopié.
    pub fn set_bars(&mut self, bars: u32) {
        let bars = bars.max(1);
        for lane in self.lanes.iter_mut() {
            let src = lane.values.clone();
            lane.values = (0..bars as usize * AUTO_STEPS_PER_BAR).map(|i| src.get(i % src.len().max(1)).copied().unwrap_or(0.5)).collect();
        }
        self.bars = bars;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pattern {
    pub name: String,
    pub bars: u32,
    pub notes: Vec<Note>,
    /// ancien emplacement de l'automation (migré en clips au chargement)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub auto: Vec<AutoLane>,
}
impl Default for Pattern {
    fn default() -> Self {
        Pattern { name: String::new(), bars: 1, notes: Vec::new(), auto: Vec::new() }
    }
}
impl Pattern {
    pub fn len_ticks(&self) -> i64 {
        self.bars.max(1) as i64 * BAR
    }
    pub fn sort(&mut self) {
        self.notes.sort_by(|a, b| a.start.cmp(&b.start).then(a.key.cmp(&b.key)));
    }
    /// Change la longueur ; en allongeant, recopie le contenu (comme Auxy).
    pub fn set_bars(&mut self, bars: u32) {
        let bars = bars.clamp(1, 8);
        let old = self.bars.max(1);
        if bars > old {
            let old_len = old as i64 * BAR;
            let mut copies = Vec::new();
            let mut k = 1;
            while (k as i64) * old_len < bars as i64 * BAR {
                for n in &self.notes {
                    let s = n.start + k as i64 * old_len;
                    if s < bars as i64 * BAR {
                        copies.push(Note { start: s, ..n.clone() });
                    }
                }
                k += 1;
            }
            self.notes.extend(copies);
            for lane in self.auto.iter_mut() {
                let src = lane.values.clone();
                lane.values = (0..bars as usize * AUTO_STEPS_PER_BAR).map(|i| src[i % src.len().max(1)]).collect();
            }
        } else {
            let len = bars as i64 * BAR;
            self.notes.retain(|n| n.start < len);
            for n in self.notes.iter_mut() {
                n.len = n.len.min(len - n.start);
            }
            for lane in self.auto.iter_mut() {
                lane.values.truncate(bars as usize * AUTO_STEPS_PER_BAR);
            }
        }
        self.bars = bars;
        self.sort();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pad {
    pub name: String,
    /// chemin du WAV (absolu, ou relatif au dossier du projet)
    pub sample: Option<String>,
    pub level: f32,
    pub pan: f32,
    pub tune: f32,
    /// 0 = lecture complète, sinon durée de fondu en secondes
    pub decay: f32,
    pub reverse: bool,
    /// 0 = aucun groupe
    pub choke: u8,
}
impl Default for Pad {
    fn default() -> Self {
        Pad { name: String::new(), sample: None, level: 0.8, pan: 0.0, tune: 0.0, decay: 0.0, reverse: false, choke: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TrackKind {
    Kit { pads: Vec<Pad> },
    Synth { preset: Box<PatchFileWrap>, lib_id: Option<String> },
    /// un son joué sur tout le clavier
    Sampler(SamplerSettings),
    /// bus de groupe : ne joue pas de notes, reçoit les pistes routées vers lui
    Bus,
}

/// Réglages d'une piste « sample mélodique ».
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SamplerSettings {
    pub sample: Option<String>,
    /// nom du son d'origine
    pub source: String,
    pub lib_id: Option<String>,
    /// note jouée à hauteur d'origine
    pub root: u8,
    /// accord fin (demi-tons)
    pub tune: f32,
    pub level: f32,
    /// début, fin, début de boucle : fractions du son (0..1)
    pub start: f32,
    pub end: f32,
    pub looped: bool,
    pub loop_start: f32,
    /// enveloppe (secondes, maintien 0..1)
    pub attack: f32,
    pub decay: f32,
    pub sustain: f32,
    pub release: f32,
    /// glissé entre les notes (secondes)
    pub glide: f32,
    pub mono: bool,
}
impl Default for SamplerSettings {
    fn default() -> Self {
        SamplerSettings {
            sample: None,
            source: String::new(),
            lib_id: None,
            root: 60,
            tune: 0.0,
            level: 1.0,
            start: 0.0,
            end: 1.0,
            looped: false,
            loop_start: 0.0,
            attack: 0.002,
            decay: 0.3,
            sustain: 1.0,
            release: 0.08,
            glide: 0.0,
            mono: false,
        }
    }
}

/// PatchFile n'implémente pas PartialEq/Debug : enveloppe comparée par sa sérialisation.
#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PatchFileWrap(pub PatchFile);
impl PartialEq for PatchFileWrap {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_string(&self.0).ok() == serde_json::to_string(&other.0).ok()
    }
}
impl std::fmt::Debug for PatchFileWrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Patch({})", self.0.name)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub id: u32,
    pub name: String,
    pub color: [u8; 3],
    pub kind: TrackKind,
    pub patterns: Vec<Pattern>,
    /// clips d'automation, activés par scène
    pub autos: Vec<AutoClip>,
    pub vol_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// −1 = passe-bas fermé, 0 = neutre, +1 = passe-haut ouvert
    pub filter: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub sc_source: Option<u32>,
    pub sc_amount: f32,
    pub sc_release: f32,
    /// chaîne d'effets d'insert, dans l'ordre (8 au plus)
    pub inserts: Vec<FxSlotFileWrap>,
    /// sortie : id d'un bus, sinon le master
    pub out: Option<u32>,
    /// anciens inserts fixes : lus à l'ouverture puis convertis (`migrate_inserts`), jamais écrits
    #[serde(skip_serializing)]
    pub fx: TrackFx,
}
impl Default for Track {
    fn default() -> Self {
        Track {
            id: 0,
            name: "Piste".into(),
            color: [120, 160, 255],
            kind: TrackKind::Kit { pads: vec![Pad::default(); PADS] },
            patterns: vec![Pattern::default()],
            autos: Vec::new(),
            vol_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            filter: 0.0,
            send_a: 0.0,
            send_b: 0.0,
            sc_source: None,
            sc_amount: 0.6,
            sc_release: 0.18,
            inserts: Vec::new(),
            out: None,
            fx: TrackFx::default(),
        }
    }
}
/// Effets d'insert au plus par piste.
pub const MAX_INSERTS: usize = 8;

impl Track {
    pub fn next_insert_id(&self) -> u32 {
        self.inserts.iter().map(|w| w.0.id).max().unwrap_or(0) + 1
    }
    /// Ajoute un effet en fin de chaîne (réglages par défaut, sauf `vals`) ; renvoie son id.
    pub fn add_insert(&mut self, kind: FxType, vals: &[(&str, f32)]) -> u32 {
        let id = self.next_insert_id();
        self.inserts.push(fx_file(kind, id, vals));
        id
    }
    /// Type et définition du réglage `i` de l'effet `id`.
    pub fn insert_def(&self, id: u32, i: usize) -> Option<(FxType, &'static ParamDef)> {
        let w = self.inserts.iter().find(|w| w.0.id == id)?;
        w.0.kind.params().get(i).map(|d| (w.0.kind, d))
    }
    pub fn is_kit(&self) -> bool {
        matches!(self.kind, TrackKind::Kit { .. })
    }
    pub fn is_synth(&self) -> bool {
        matches!(self.kind, TrackKind::Synth { .. })
    }
    pub fn is_bus(&self) -> bool {
        matches!(self.kind, TrackKind::Bus)
    }
    pub fn icon(&self) -> &'static str {
        match self.kind {
            TrackKind::Kit { .. } => "🔊",
            TrackKind::Synth { .. } => "🎹",
            TrackKind::Sampler(_) => "🎵",
            TrackKind::Bus => "🔀",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub name: String,
    /// pattern joué par piste (index dans track.patterns), par id de piste
    pub slots: Vec<(u32, Option<usize>)>,
    /// longueur imposée en mesures (sinon le plus long pattern)
    pub bars: Option<u32>,
    pub repeats: u32,
    /// boucle sur cette scène, même en mode Morceau (on en sort avec scène suivante/précédente)
    pub hold: bool,
    /// clip d'automation actif par piste (index dans track.autos), par id de piste
    pub autos: Vec<(u32, Option<usize>)>,
    /// mesure de départ dans les patterns et clips (0 = 1re mesure), comme Auxy
    pub start: u32,
}
impl Default for Scene {
    fn default() -> Self {
        Scene { name: "Scène".into(), slots: Vec::new(), bars: None, repeats: 1, hold: false, autos: Vec::new(), start: 0 }
    }
}
impl Scene {
    /// Décalage de départ dans les patterns, en ticks.
    pub fn start_ticks(&self) -> i64 {
        self.start as i64 * BAR
    }
    pub fn auto_for(&self, track_id: u32) -> Option<usize> {
        self.autos.iter().find(|(id, _)| *id == track_id).and_then(|(_, c)| *c)
    }
    pub fn set_auto(&mut self, track_id: u32, c: Option<usize>) {
        if let Some(s) = self.autos.iter_mut().find(|(id, _)| *id == track_id) {
            s.1 = c;
        } else {
            self.autos.push((track_id, c));
        }
    }
    pub fn pattern_for(&self, track_id: u32) -> Option<usize> {
        self.slots.iter().find(|(id, _)| *id == track_id).and_then(|(_, p)| *p)
    }
    pub fn set_pattern(&mut self, track_id: u32, p: Option<usize>) {
        if let Some(s) = self.slots.iter_mut().find(|(id, _)| *id == track_id) {
            s.1 = p;
        } else {
            self.slots.push((track_id, p));
        }
    }
    pub fn len_bars(&self, tracks: &[Track]) -> u32 {
        if let Some(b) = self.bars {
            return b.max(1);
        }
        tracks
            .iter()
            .filter(|t| !t.is_bus())
            .filter_map(|t| self.pattern_for(t.id).and_then(|p| t.patterns.get(p)).map(|p| p.bars))
            .max()
            .unwrap_or(1)
            .max(1)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub bpm: f32,
    /// 0..1 ; 1 = feel triolet
    pub swing: f32,
    /// swing sur les croches au lieu des doubles-croches
    pub swing8: bool,
    pub key: u8,
    pub scale: usize,
    pub tracks: Vec<Track>,
    pub scenes: Vec<Scene>,
    pub return_a: Vec<FxSlotFileWrap>,
    pub return_b: Vec<FxSlotFileWrap>,
    pub master_fx: Vec<FxSlotFileWrap>,
    pub ret_a_db: f32,
    pub ret_b_db: f32,
    pub master_db: f32,
    /// limiteur true-peak en sortie du master
    pub master_limit: bool,
    /// plafond du limiteur (dBTP)
    pub master_ceiling_db: f32,
    pub metronome: bool,
    pub next_id: u32,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FxSlotFileWrap(pub FxSlotFile);
impl PartialEq for FxSlotFileWrap {
    fn eq(&self, other: &Self) -> bool {
        serde_json::to_string(&self.0).ok() == serde_json::to_string(&other.0).ok()
    }
}
impl std::fmt::Debug for FxSlotFileWrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Fx({:?})", self.0.kind)
    }
}

fn fx_file(kind: FxType, id: u32, overrides: &[(&str, f32)]) -> FxSlotFileWrap {
    let mut p = std::collections::BTreeMap::new();
    for d in kind.params() {
        p.insert(d.id.clone(), d.def);
    }
    for (k, v) in overrides {
        p.insert(k.to_string(), *v);
    }
    FxSlotFileWrap(FxSlotFile { id, kind, on: true, p, key: None })
}

impl Default for Project {
    fn default() -> Self {
        Project {
            format: "acafly-grid".into(),
            version: 1,
            name: "Nouveau projet".into(),
            bpm: 124.0,
            swing: 0.0,
            swing8: false,
            key: 9,
            scale: 2,
            tracks: Vec::new(),
            scenes: vec![Scene { name: "Scène 1".into(), ..Scene::default() }],
            return_a: vec![fx_file(FxType::Reverb, 1, &[("mix", 1.0), ("decay", 2.2)])],
            return_b: vec![fx_file(FxType::Delay, 1, &[("mix", 1.0), ("sync", 10.0), ("mode", 1.0), ("feedback", 0.45)])],
            master_fx: Vec::new(),
            ret_a_db: 0.0,
            ret_b_db: 0.0,
            master_db: 0.0,
            master_limit: false,
            master_ceiling_db: -1.0,
            metronome: false,
            next_id: 1,
        }
    }
}

pub const COLORS: [[u8; 3]; 8] = [[255, 120, 90], [255, 190, 70], [130, 220, 120], [80, 200, 230], [120, 140, 255], [200, 120, 255], [255, 110, 180], [180, 180, 190]];

impl Project {
    pub fn new_track(&mut self, kit: bool, name: &str, preset: Option<PatchFile>) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let kind = if kit {
            TrackKind::Kit { pads: vec![Pad::default(); PADS] }
        } else {
            TrackKind::Synth { preset: Box::new(PatchFileWrap(preset.unwrap_or_default())), lib_id: None }
        };
        let color = COLORS[self.tracks.len() % COLORS.len()];
        self.tracks.push(Track { id, name: name.to_string(), color, kind, ..Track::default() });
        // la nouvelle piste joue son premier pattern dans la scène 1 si elle est vide
        if let Some(s) = self.scenes.first_mut() {
            if s.pattern_for(id).is_none() {
                s.set_pattern(id, Some(0));
            }
        }
        id
    }
    pub fn track_index(&self, id: u32) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }

    /// Nouveau bus de groupe (en fin de liste) ; renvoie son id.
    pub fn new_bus(&mut self, name: &str) -> u32 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let color = COLORS[self.tracks.len() % COLORS.len()];
        self.tracks.push(Track { id, name: name.to_string(), color, kind: TrackKind::Bus, ..Track::default() });
        id
    }
    /// Bus de sortie effectif de la piste `ti` (index), s'il existe.
    pub fn parent_of(&self, ti: usize) -> Option<usize> {
        let t = self.tracks.get(ti)?;
        let j = self.track_index(t.out?)?;
        (j != ti && self.tracks[j].is_bus()).then_some(j)
    }
    /// La piste `ti` peut-elle sortir dans le bus `dest` (id) sans former de boucle ?
    pub fn can_route(&self, ti: usize, dest: u32) -> bool {
        let Some(mut j) = self.track_index(dest) else { return false };
        if j == ti || !self.tracks[j].is_bus() {
            return false;
        }
        // remonte la chaîne du bus visé : elle ne doit pas repasser par `ti`
        for _ in 0..self.tracks.len() {
            match self.parent_of(j) {
                Some(p) if p == ti => return false,
                Some(p) => j = p,
                None => return true,
            }
        }
        false
    }
    /// Retire toutes les références à la piste `id` (avant sa suppression) :
    /// ses pistes routées passent dans son propre bus de sortie, sidechains coupés.
    pub fn unlink_track(&mut self, id: u32) {
        let up = self.tracks.iter().find(|t| t.id == id).and_then(|t| t.out);
        for t in self.tracks.iter_mut() {
            if t.out == Some(id) {
                t.out = up.filter(|&u| u != t.id);
            }
            if t.sc_source == Some(id) {
                t.sc_source = None;
            }
            for w in t.inserts.iter_mut() {
                if w.0.key == Some(id) {
                    w.0.key = None;
                }
            }
        }
    }

    /// Démo de départ : kit + basse, 2 scènes.
    pub fn demo() -> Project {
        let mut p = Project::default();
        p.name = "Démo".into();
        let kit = p.new_track(true, "Drums", None);
        let presets = crate::dsp::patch::factory_presets();
        let bass = presets.iter().find(|x| x.category == "Bass").map(|x| x.to_file());
        let b = p.new_track(false, "Basse", bass);
        let ki = p.track_index(kit).unwrap();
        // pattern 0 : kick 4/4 + hats
        {
            let t = &mut p.tracks[ki];
            if let TrackKind::Kit { pads } = &mut t.kind {
                pads[0].name = "Kick".into();
                pads[1].name = "Snare".into();
                pads[2].name = "Hat".into();
            }
            let pat = &mut t.patterns[0];
            for beat in 0..4 {
                pat.notes.push(Note { start: beat * PPQ, len: PPQ / 4, key: 0, vel: 1.0 });
                pat.notes.push(Note { start: beat * PPQ + PPQ / 2, len: PPQ / 4, key: 2, vel: 0.7 });
            }
            pat.notes.push(Note { start: PPQ, len: PPQ / 4, key: 1, vel: 0.9 });
            pat.notes.push(Note { start: 3 * PPQ, len: PPQ / 4, key: 1, vel: 0.9 });
            pat.sort();
        }
        let bi = p.track_index(b).unwrap();
        {
            let t = &mut p.tracks[bi];
            t.sc_source = Some(kit);
            let pat = &mut t.patterns[0];
            pat.bars = 2;
            let line = [(0, 33), (3, 33), (6, 36), (8, 33), (11, 40), (14, 38), (16, 33), (19, 33), (22, 36), (24, 31), (27, 31), (30, 28)];
            for (step, key) in line {
                pat.notes.push(Note { start: step * PPQ / 4, len: PPQ / 4 * 2, key, vel: 0.85 });
            }
            pat.sort();
        }
        p.scenes[0] = Scene { name: "Intro".into(), slots: vec![(kit, Some(0)), (b, None)], bars: Some(2), repeats: 2, hold: false, autos: Vec::new(), start: 0 };
        p.scenes.push(Scene { name: "Drop".into(), slots: vec![(kit, Some(0)), (b, Some(0))], bars: None, repeats: 2, hold: false, autos: Vec::new(), start: 0 });
        p
    }

    // ---------- fichiers ----------

    /// Sauvegarde dans `dir` (dossier du projet) en rapatriant les fichiers externes dans `dir/files`.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let files = dir.join("files");
        std::fs::create_dir_all(&files).map_err(|e| e.to_string())?;
        let mut copy = self.clone();
        let localize = |s: &mut String| {
            let p = PathBuf::from(&*s);
            if !p.is_absolute() {
                return;
            }
            if let Some(name) = p.file_name() {
                // nom unique : dossier parent + nom, sauf si le fichier vient déjà d'un dossier `files` de projet
                let parent = p.parent().and_then(|x| x.file_name()).map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                let target_name = if parent == "files" {
                    name.to_string_lossy().to_string()
                } else {
                    crate::util::safe_name(&format!("{parent} - {}", name.to_string_lossy()))
                };
                let target = files.join(&target_name);
                if !target.exists() {
                    let _ = std::fs::copy(&p, &target);
                }
                if target.exists() {
                    *s = format!("files/{target_name}");
                }
            }
        };
        for t in copy.tracks.iter_mut() {
            match &mut t.kind {
                TrackKind::Kit { pads } => {
                    for pad in pads.iter_mut() {
                        if let Some(s) = pad.sample.as_mut() {
                            localize(s);
                        }
                    }
                }
                TrackKind::Sampler(sm) => {
                    if let Some(s) = sm.sample.as_mut() {
                        localize(s);
                    }
                }
                TrackKind::Synth { preset, .. } => {
                    for tr in preset.0.tables.iter_mut() {
                        if let TableRef::File(s) = tr {
                            localize(s);
                        }
                    }
                    for s in preset.0.samples.iter_mut().flatten() {
                        localize(s);
                    }
                }
                TrackKind::Bus => {}
            }
        }
        let json = serde_json::to_string_pretty(&copy).map_err(|e| e.to_string())?;
        crate::util::write_atomic(&dir.join("project.json"), json.as_bytes())
    }

    pub fn load(dir: &Path) -> Result<Project, String> {
        let s = std::fs::read_to_string(dir.join("project.json")).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut p: Project = serde_json::from_str(&s).map_err(|e| format!("projet invalide : {e}"))?;
        // chemins relatifs → absolus
        let abs = |s: &mut String| {
            let pb = PathBuf::from(&*s);
            if !pb.is_absolute() {
                *s = dir.join(pb).to_string_lossy().to_string();
            }
        };
        for t in p.tracks.iter_mut() {
            match &mut t.kind {
                TrackKind::Kit { pads } => {
                    pads.resize(PADS, Pad::default());
                    for pad in pads.iter_mut() {
                        if let Some(s) = pad.sample.as_mut() {
                            abs(s);
                        }
                    }
                }
                TrackKind::Sampler(sm) => {
                    if let Some(s) = sm.sample.as_mut() {
                        abs(s);
                    }
                }
                TrackKind::Synth { preset, .. } => {
                    for tr in preset.0.tables.iter_mut() {
                        if let TableRef::File(s) = tr {
                            abs(s);
                        }
                    }
                    for s in preset.0.samples.iter_mut().flatten() {
                        abs(s);
                    }
                }
                TrackKind::Bus => {}
            }
            for pat in t.patterns.iter_mut() {
                pat.sort();
            }
            migrate_filter(t);
            migrate_inserts(t);
        }
        p.migrate_autos();
        Ok(p)
    }

    /// Ancien format : l'automation était dans les patterns. Chaque pattern automatisé
    /// devient un clip, actif dans toutes les scènes où ce pattern joue.
    pub fn migrate_autos(&mut self) {
        for t in self.tracks.iter_mut() {
            for pi in 0..t.patterns.len() {
                if t.patterns[pi].auto.is_empty() {
                    continue;
                }
                let lanes = std::mem::take(&mut t.patterns[pi].auto);
                let ci = t.autos.len();
                t.autos.push(AutoClip { name: String::new(), bars: t.patterns[pi].bars.max(1), lanes });
                for s in self.scenes.iter_mut() {
                    if s.pattern_for(t.id) == Some(pi) && s.auto_for(t.id).is_none() {
                        s.set_auto(t.id, Some(ci));
                    }
                }
            }
        }
    }
}

// ---------- édition (sélection par indices, tenue à jour par l'interface) ----------

/// Rang d'une touche dans la liste des rangées affichées (sinon la plus proche).
fn row_of(rows: &[i32], key: i32) -> usize {
    rows.iter().position(|k| *k == key).unwrap_or_else(|| (0..rows.len()).min_by_key(|&i| (rows[i] - key).abs()).unwrap_or(0))
}

/// Déplace l'élément `from` pour qu'il se retrouve juste avant l'élément `to` actuel (`to = len` : à la fin).
/// Renvoie le nouvel index de l'élément déplacé.
pub fn move_item<T>(v: &mut Vec<T>, from: usize, to: usize) -> usize {
    if from >= v.len() {
        return from;
    }
    let to = to.min(v.len());
    let item = v.remove(from);
    let dst = if to > from { to - 1 } else { to };
    v.insert(dst, item);
    dst
}

impl Pattern {
    /// Trie les notes en conservant la sélection (indices).
    pub fn sort_keep(&mut self, sel: &mut Vec<usize>) {
        let mut order: Vec<usize> = (0..self.notes.len()).collect();
        order.sort_by(|&a, &b| self.notes[a].start.cmp(&self.notes[b].start).then(self.notes[a].key.cmp(&self.notes[b].key)));
        let old = std::mem::take(&mut self.notes);
        self.notes = order.iter().map(|&i| old[i].clone()).collect();
        *sel = (0..order.len()).filter(|&p| sel.contains(&order[p])).collect();
    }
    pub fn delete_notes(&mut self, sel: &[usize]) {
        let mut i = 0;
        self.notes.retain(|_| {
            let keep = !sel.contains(&i);
            i += 1;
            keep
        });
    }
    pub fn copy_notes(&self, sel: &[usize]) -> Vec<Note> {
        sel.iter().filter_map(|&i| self.notes.get(i).cloned()).collect()
    }
    /// Ajoute des notes (aux mêmes positions), sans doublons ; renvoie la sélection des notes collées.
    pub fn paste_notes(&mut self, notes: &[Note], offset: i64) -> Vec<usize> {
        let len = self.len_ticks();
        let first = self.notes.len();
        for n in notes {
            let start = n.start + offset;
            if start < 0 || start >= len {
                continue;
            }
            let m = Note { start, len: n.len.min(len - start), ..n.clone() };
            if !self.notes.iter().any(|x| x.start == m.start && x.key == m.key) {
                self.notes.push(m);
            }
        }
        let mut sel: Vec<usize> = (first..self.notes.len()).collect();
        self.sort_keep(&mut sel);
        sel
    }
    /// Recopie la sélection juste après elle-même ; renvoie la sélection des copies.
    pub fn duplicate_notes(&mut self, sel: &[usize], unit: i64) -> Vec<usize> {
        let notes = self.copy_notes(sel);
        let (Some(a), Some(b)) = (notes.iter().map(|n| n.start).min(), notes.iter().map(|n| n.start + n.len).max()) else { return Vec::new() };
        let span = ((b - a + unit - 1) / unit.max(1) * unit).max(unit);
        self.paste_notes(&notes, span)
    }
    /// Déplace un groupe à partir de son état d'origine (`orig` : index, note avant le geste).
    /// `drow` compte en rangées de `rows` (ordre d'affichage), le groupe reste entier dans le pattern.
    pub fn move_notes(&mut self, orig: &[(usize, Note)], dt: i64, drow: i32, rows: &[i32]) {
        if orig.is_empty() || rows.is_empty() {
            return;
        }
        let len = self.len_ticks();
        let lo = orig.iter().map(|(_, n)| -n.start).max().unwrap_or(0);
        let hi = orig.iter().map(|(_, n)| len - n.start - n.len.min(len)).min().unwrap_or(0);
        let dt = dt.clamp(lo, hi.max(lo));
        let r: Vec<i32> = orig.iter().map(|(_, n)| row_of(rows, n.key as i32) as i32).collect();
        let rlo = -r.iter().copied().min().unwrap_or(0);
        let rhi = rows.len() as i32 - 1 - r.iter().copied().max().unwrap_or(0);
        let drow = drow.clamp(rlo, rhi.max(rlo));
        for ((i, n), r) in orig.iter().zip(r) {
            if let Some(m) = self.notes.get_mut(*i) {
                m.start = n.start + dt;
                m.key = if drow == 0 { n.key } else { rows[(r + drow) as usize].clamp(0, 127) as u8 };
            }
        }
    }
    /// Allonge ou raccourcit un groupe (même écart pour toutes les notes).
    pub fn resize_notes(&mut self, orig: &[(usize, Note)], dlen: i64, unit: i64) {
        let len = self.len_ticks();
        for (i, n) in orig {
            if let Some(m) = self.notes.get_mut(*i) {
                m.len = (n.len + dlen).max(unit).min(len - n.start).max(1);
            }
        }
    }
}

impl Project {
    pub fn delete_track(&mut self, ti: usize) {
        if ti >= self.tracks.len() {
            return;
        }
        let id = self.tracks[ti].id;
        self.unlink_track(id);
        self.tracks.remove(ti);
        for s in self.scenes.iter_mut() {
            s.slots.retain(|(x, _)| *x != id);
            s.autos.retain(|(x, _)| *x != id);
        }
        for t in self.tracks.iter_mut() {
            if t.sc_source == Some(id) {
                t.sc_source = None;
            }
        }
    }
    /// Copie une piste juste après l'originale (mêmes patterns dans chaque scène).
    pub fn duplicate_track(&mut self, ti: usize) -> Option<usize> {
        if ti >= self.tracks.len() || self.tracks.len() >= MAX_TRACKS {
            return None;
        }
        let mut t = self.tracks[ti].clone();
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let old = t.id;
        t.id = id;
        t.name = format!("{} (copie)", t.name);
        t.solo = false;
        for s in self.scenes.iter_mut() {
            let p = s.pattern_for(old);
            s.set_pattern(id, p);
            let c = s.auto_for(old);
            if c.is_some() {
                s.set_auto(id, c);
            }
        }
        self.tracks.insert(ti + 1, t);
        Some(ti + 1)
    }
    pub fn delete_pattern(&mut self, ti: usize, del: usize) {
        let Some(t) = self.tracks.get_mut(ti) else { return };
        if t.patterns.len() <= 1 || del >= t.patterns.len() {
            return;
        }
        t.patterns.remove(del);
        let tid = t.id;
        for s in self.scenes.iter_mut() {
            if let Some(sl) = s.slots.iter_mut().find(|(id, _)| *id == tid) {
                sl.1 = match sl.1 {
                    Some(p) if p == del => None,
                    Some(p) if p > del => Some(p - 1),
                    x => x,
                };
            }
        }
    }
    /// Supprime un clip d'automation ; les scènes qui pointaient plus loin sont décalées.
    pub fn delete_auto(&mut self, ti: usize, del: usize) {
        let Some(t) = self.tracks.get_mut(ti) else { return };
        if del >= t.autos.len() {
            return;
        }
        t.autos.remove(del);
        let tid = t.id;
        for s in self.scenes.iter_mut() {
            if let Some(sl) = s.autos.iter_mut().find(|(id, _)| *id == tid) {
                sl.1 = match sl.1 {
                    Some(c) if c == del => None,
                    Some(c) if c > del => Some(c - 1),
                    x => x,
                };
            }
        }
    }
    /// Copie un clip juste après l'original (les scènes qui pointaient plus loin sont décalées).
    pub fn duplicate_auto(&mut self, ti: usize, ci: usize) -> Option<usize> {
        let t = self.tracks.get_mut(ti)?;
        let c = t.autos.get(ci)?.clone();
        t.autos.insert(ci + 1, c);
        let tid = t.id;
        for s in self.scenes.iter_mut() {
            if let Some(Some(x)) = s.autos.iter_mut().find(|(id, _)| *id == tid).map(|sl| &mut sl.1) {
                if *x > ci {
                    *x += 1;
                }
            }
        }
        Some(ci + 1)
    }
    pub fn duplicate_scene(&mut self, si: usize) -> Option<usize> {
        if si >= self.scenes.len() || self.scenes.len() >= MAX_SCENES {
            return None;
        }
        let mut s = self.scenes[si].clone();
        s.name = format!("{} (copie)", s.name);
        self.scenes.insert(si + 1, s);
        Some(si + 1)
    }
    pub fn delete_scene(&mut self, si: usize) -> bool {
        if self.scenes.len() <= 1 || si >= self.scenes.len() {
            return false;
        }
        self.scenes.remove(si);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routage_sauve_et_relu() {
        let mut p = Project::demo();
        let b = p.new_bus("Bus");
        p.tracks[1].out = Some(b);
        let kid = p.tracks[0].id;
        let id = p.tracks[1].add_insert(crate::params::FxType::TrackScComp, &[("ratio", 20.0)]);
        p.tracks[1].inserts.iter_mut().find(|w| w.0.id == id).unwrap().0.key = Some(kid);
        let q: Project = serde_json::from_str(&serde_json::to_string_pretty(&p).unwrap()).unwrap();
        let bi = q.track_index(b).unwrap();
        assert!(q.tracks[bi].is_bus());
        assert_eq!(q.tracks[1].out, Some(b));
        assert_eq!(q.tracks[1].inserts.last().unwrap().0.key, Some(kid));
        assert_eq!(q.tracks[1].inserts.last().unwrap().0.kind, crate::params::FxType::TrackScComp);
        assert_eq!(q.parent_of(1), Some(bi));
    }

    #[test]
    fn routage_sans_boucle() {
        let mut p = Project::demo();
        let a = p.new_bus("A");
        let b = p.new_bus("B");
        let (ia, ib) = (p.track_index(a).unwrap(), p.track_index(b).unwrap());
        assert!(p.can_route(0, a));
        assert!(!p.can_route(0, p.tracks[1].id), "une piste normale n'est pas un bus");
        assert!(!p.can_route(ia, a), "pas sur soi-même");
        p.tracks[ia].out = Some(b);
        assert!(!p.can_route(ib, a), "B -> A -> B : boucle");
        p.tracks[0].out = Some(a);
        assert_eq!(p.parent_of(0), Some(ia));
        // supprimer A : la piste passe dans B (la sortie de A)
        p.delete_track(ia);
        let ib = p.track_index(b).unwrap();
        assert_eq!(p.parent_of(0), Some(ib));
    }

    #[test]
    fn migration_des_anciens_inserts() {
        let mut t = Track::default();
        t.fx.dist = true;
        t.fx.dist_type = 2;
        t.fx.dist_drive = 0.7;
        t.fx.hp = true;
        t.fx.hp_freq = 150.0;
        t.fx.comp = false;
        t.fx.comp_amount = 0.4;
        // lane sur un effet éteint : l'effet est créé, éteint
        t.autos.push(AutoClip { name: String::new(), bars: 1, lanes: vec![AutoLane { target: AutoTarget::Fx(FxParam::CompAmount), values: vec![0.3; 16] }, AutoLane { target: AutoTarget::Fx(FxParam::DistMix), values: vec![0.5; 16] }] });
        migrate_inserts(&mut t);
        let k: Vec<(FxType, bool)> = t.inserts.iter().map(|w| (w.0.kind, w.0.on)).collect();
        assert_eq!(k, [(FxType::TrackDist, true), (FxType::TrackHp, true), (FxType::TrackComp, false)]);
        assert_eq!(t.inserts[0].0.p["type"], 2.0);
        assert_eq!(t.inserts[0].0.p["drive"], 0.7);
        assert_eq!(t.inserts[1].0.p["freq"], 150.0);
        assert_eq!(t.inserts[2].0.p["amount"], 0.4);
        let ids: Vec<u32> = t.inserts.iter().map(|w| w.0.id).collect();
        assert_eq!(t.autos[0].lanes[0].target, AutoTarget::Insert(ids[2], 0));
        assert_eq!(t.autos[0].lanes[1].target, AutoTarget::Insert(ids[0], 2));
        assert_eq!(t.insert_def(ids[0], 2).unwrap().1.id, "mix");
        assert_eq!(t.fx, TrackFx::default());
        // deuxième passage : rien ne bouge
        let avant = t.clone();
        migrate_inserts(&mut t);
        assert_eq!(t, avant);
        // l'ancien champ n'est plus écrit
        let json = serde_json::to_string(&t).unwrap();
        assert!(!json.contains("\"fx\""), "{json}");
        // chaque ancien réglage a la même plage dans l'effet simple
        for fp in FxParam::ALL {
            let d = &fp.unit().fx_type().params()[fp.slot_index()];
            assert_eq!((d.min, d.max, d.def, d.label), (fp.def().min, fp.def().max, fp.def().def, fp.def().label), "{fp:?}");
        }
    }
    fn n(start: i64, key: u8) -> Note {
        Note { start, len: 240, key, vel: 0.8 }
    }
    #[test]
    fn tri_garde_la_selection() {
        let mut p = Pattern::default();
        p.notes = vec![n(960, 60), n(0, 62), n(480, 64)];
        let mut sel = vec![0, 2];
        p.sort_keep(&mut sel);
        let keys: Vec<u8> = sel.iter().map(|&i| p.notes[i].key).collect();
        assert_eq!(keys, vec![64, 60]);
        assert_eq!(p.notes[0].start, 0);
    }
    #[test]
    fn deplacement_groupe_borne() {
        let mut p = Pattern::default(); // 1 mesure = 3840 ticks
        p.notes = vec![n(0, 60), n(3360, 62)];
        let rows: Vec<i32> = (24..=108).rev().collect();
        let orig: Vec<(usize, Note)> = p.notes.iter().cloned().enumerate().collect();
        p.move_notes(&orig, 1000, 0, &rows);
        assert_eq!(p.notes[1].start + p.notes[1].len, 3840); // bloqué au bord, groupe intact
        assert_eq!(p.notes[0].start, 240);
        p.move_notes(&orig, -500, -2, &rows); // vers le haut = 2 demi-tons
        assert_eq!((p.notes[0].start, p.notes[0].key, p.notes[1].key), (0, 62, 64));
        // gamme : C majeur, une rangée vers le haut depuis E = F
        let rows: Vec<i32> = (24..=108).rev().filter(|k| in_scale(0, 1, *k)).collect();
        let orig = vec![(0, n(0, 64))];
        p.move_notes(&orig, 0, -1, &rows);
        assert_eq!(p.notes[0].key, 65);
    }
    #[test]
    fn copier_coller_dupliquer_supprimer() {
        let mut p = Pattern::default();
        p.notes = vec![n(0, 60), n(480, 62), n(960, 64)];
        let c = p.copy_notes(&[0, 1]);
        assert!(p.paste_notes(&c, 0).is_empty()); // déjà présentes
        let sel = p.duplicate_notes(&[0, 1], 240);
        assert_eq!(p.notes.len(), 5);
        let starts: Vec<i64> = sel.iter().map(|&i| p.notes[i].start).collect();
        assert_eq!(starts, vec![720, 1200]);
        p.delete_notes(&sel);
        assert_eq!(p.notes.len(), 3);
        let sel = p.paste_notes(&c, 3600); // la 2e tombe hors du pattern
        assert_eq!(sel.len(), 1);
        assert_eq!(p.notes[sel[0]].len, 240);
    }
    #[test]
    fn reordonner_et_supprimer() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        assert_eq!(move_item(&mut v, 0, 3), 2);
        assert_eq!(v, vec!['b', 'c', 'a', 'd']);
        assert_eq!(move_item(&mut v, 3, 0), 0);
        assert_eq!(v, vec!['d', 'b', 'c', 'a']);
        let mut p = Project::demo();
        let id0 = p.tracks[0].id;
        let ti = p.duplicate_track(0).unwrap();
        let id1 = p.tracks[ti].id;
        assert_eq!(p.scenes[0].pattern_for(id1), p.scenes[0].pattern_for(id0));
        p.delete_track(0);
        assert!(p.scenes.iter().all(|s| s.slots.iter().all(|(x, _)| *x != id0)));
        let t = &mut p.tracks[0];
        t.patterns.push(Pattern::default());
        t.patterns.push(Pattern::default());
        p.scenes[0].set_pattern(id1, Some(2));
        p.delete_pattern(0, 1);
        assert_eq!(p.scenes[0].pattern_for(id1), Some(1));
        let ns = p.scenes.len();
        assert_eq!(p.duplicate_scene(0), Some(1));
        assert!(p.delete_scene(1));
        assert_eq!(p.scenes.len(), ns);
    }
    #[test]
    fn allonger_recopie() {
        let mut p = Pattern::default();
        p.notes.push(Note { start: 0, len: 240, key: 60, vel: 1.0 });
        p.set_bars(4);
        assert_eq!(p.notes.len(), 4);
        p.set_bars(2);
        assert_eq!(p.notes.len(), 2);
    }
    #[test]
    fn json_projet() {
        let p = Project::demo();
        let s = serde_json::to_string(&p).unwrap();
        let q: Project = serde_json::from_str(&s).unwrap();
        assert_eq!(p, q);
        assert_eq!(p.scenes[0].len_bars(&p.tracks), 2);
        assert_eq!(p.scenes[1].len_bars(&p.tracks), 2);
    }
    #[test]
    fn gammes() {
        assert!(in_scale(9, 2, 69)); // A mineur : A
        assert!(!in_scale(9, 2, 70)); // A#
    }

    #[test]
    fn ancien_projet_avec_filtre() {
        let mut p = Project::demo();
        p.tracks[0].filter = -0.5;
        p.tracks[1].filter = 0.5;
        p.tracks[0].patterns[0].auto.push(AutoLane { target: AutoTarget::Filter, values: vec![0.2; 16] });
        // ancien format : ni `fx` ni nouvelles cibles
        let mut v = serde_json::to_value(&p).unwrap();
        for t in v["tracks"].as_array_mut().unwrap() {
            t.as_object_mut().unwrap().remove("fx");
        }
        let dir = std::env::temp_dir().join(format!("acafly-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("project.json"), serde_json::to_string(&v).unwrap()).unwrap();
        let q = Project::load(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let (a, b) = (&q.tracks[0], &q.tracks[1]);
        // ancien filtre → passe-bas / passe-haut, puis chaîne d'effets
        let kinds = |t: &Track| t.inserts.iter().map(|w| w.0.kind).collect::<Vec<_>>();
        assert_eq!(kinds(a), [FxType::TrackLp]);
        assert_eq!(a.filter, 0.0);
        assert!((a.inserts[0].0.p["freq"] - 20000.0 * (60.0f32 / 20000.0).powf(0.5)).abs() < 1.0);
        assert_eq!(kinds(b), [FxType::TrackHp]);
        // l'automation du pattern est devenue un clip, actif là où le pattern joue
        assert!(a.patterns[0].auto.is_empty());
        assert_eq!(a.autos[0].lanes[0].target, AutoTarget::Filter);
        assert_eq!(a.autos[0].bars, a.patterns[0].bars);
        for s in &q.scenes {
            let expect = if s.pattern_for(a.id) == Some(0) { Some(0) } else { None };
            assert_eq!(s.auto_for(a.id), expect);
        }
        // aller-retour : rien ne se perd, plus de champ `auto` dans les patterns
        let j = serde_json::to_string(&q).unwrap();
        assert!(!j.contains("\"auto\":"));
        let r: Project = serde_json::from_str(&j).unwrap();
        assert_eq!(r.tracks[0].autos, q.tracks[0].autos);
        assert_eq!(r.scenes, q.scenes);
        assert_eq!(TrackFx { hp: false, hp_freq: 200.0, hp_res: 0.2, ..b.fx }, TrackFx::default());
    }

    #[test]
    fn cibles_d_effets_serialisees_par_nom() {
        let s = serde_json::to_string(&AutoTarget::Fx(FxParam::LpFreq)).unwrap();
        assert_eq!(s, r#"{"Fx":"LpFreq"}"#);
        for p in FxParam::ALL {
            let d = p.def();
            assert!(d.def >= d.min && d.def <= d.max, "{}", d.label);
            assert_eq!(p.get(&TrackFx::default()), d.def);
        }
    }
}
