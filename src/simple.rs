//! Mode Simple de Forge : 6 réglages-concepts qui écrivent de VRAIES valeurs dans le patch
//! (visibles telles quelles en mode Expert), calculées à partir d'un instantané de base.
//! Bouton au centre (0,5) = le son tel qu'il a été chargé. Ce qui s'ajoute (filtre, effets,
//! LFO) entre à zéro pour qu'il n'y ait pas de saut quand on quitte le centre.

use crate::dsp::patch::{FxSlot, ModDst, ModRow, Patch};
use crate::params::{pid, FxType, ModSrc, PARAMS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Kick,
    Basse,
    Lead,
    Nappe,
    Stab,
    Perc,
    Hat,
}

impl Kind {
    pub const ALL: [Kind; 7] = [Kind::Kick, Kind::Basse, Kind::Lead, Kind::Nappe, Kind::Stab, Kind::Perc, Kind::Hat];
    pub fn label(self) -> &'static str {
        match self {
            Kind::Kick => "Kick",
            Kind::Basse => "Basse",
            Kind::Lead => "Lead",
            Kind::Nappe => "Nappe",
            Kind::Stab => "Stab / pluck",
            Kind::Perc => "Perc / snare / clap",
            Kind::Hat => "Hat / cymbale",
        }
    }
    /// Catégories de la bibliothèque couvertes par ce type (la première sert à l'enregistrement).
    pub fn categories(self) -> &'static [&'static str] {
        match self {
            Kind::Kick => &["Kick"],
            Kind::Basse => &["Bass"],
            Kind::Lead => &["Lead", "Synth", "Arp", "Acoustique", "Loop", "Autre"],
            Kind::Nappe => &["Pad"],
            Kind::Stab => &["Pluck", "Keys"],
            Kind::Perc => &["Perc", "Snare", "Clap", "FX"],
            Kind::Hat => &["Hat"],
        }
    }
    pub fn from_category(cat: &str) -> Kind {
        Kind::ALL.into_iter().find(|k| k.categories().contains(&cat)).unwrap_or(Kind::Lead)
    }
    /// basses mono : l'élargissement ne touche pas le grave
    fn low_end(self) -> bool {
        matches!(self, Kind::Kick | Kind::Basse)
    }
    fn drum(self) -> bool {
        matches!(self, Kind::Kick | Kind::Perc | Kind::Hat)
    }
}

pub const N: usize = 6;
pub const BRILLANCE: usize = 0;
pub const PUNCH: usize = 1;
pub const LONGUEUR: usize = 2;
pub const GRAS: usize = 3;
pub const LARGEUR: usize = 4;
pub const MOUVEMENT: usize = 5;
pub const NAMES: [&str; N] = ["Brillance", "Punch", "Longueur", "Gras", "Largeur", "Mouvement"];

/// Bouton proposé pour ce type de son. Mouvement n'a pas de sens sur un one-shot de batterie :
/// le pad rejoue un WAV rendu une fois, tous les coups seraient identiques.
/// Gras n'a pas de sens sur un hat (pas de corps à épaissir).
pub fn available(i: usize, k: Kind) -> bool {
    !(i == MOUVEMENT && k.drum()) && !(i == GRAS && k == Kind::Hat)
}

/// Texte de survol : ce que fait le bouton et pourquoi, selon le type de son.
pub fn why(i: usize, k: Kind) -> String {
    let base = match i {
        BRILLANCE => "Ferme ou ouvre les aigus. À gauche : filtre passe-bas qui assombrit. À droite : filtre plus ouvert, ou aigus remontés à l'égaliseur.",
        PUNCH => "Règle l'impact du début de la note. À droite : attaque plus sèche, enveloppes de hauteur/filtre plus fortes, compresseur lent qui laisse passer le transitoire. À gauche : attaque adoucie.",
        LONGUEUR => "Règle la durée du son : decay et release de l'enveloppe d'ampli. À gauche, le son retombe aussi plus bas (sustain réduit).",
        GRAS => "Règle l'épaisseur. À droite : saturation et grave remonté. À gauche : saturation réduite et grave allégé.",
        LARGEUR => "Règle l'image stéréo. À droite : chorus et élargissement. À gauche : vers le mono.",
        MOUVEMENT => "Fait vivre le son dans le temps : un LFO calé sur le tempo fait respirer le filtre. À gauche : réduit les modulations déjà présentes.",
        _ => "",
    };
    let tip = match (i, k) {
        (BRILLANCE, Kind::Kick) => "Kick : à gauche, le clic s'efface et il ne reste que le corps.",
        (BRILLANCE, Kind::Hat) => "Hat : à gauche, plus feutré ; à droite, plus de grésillement.",
        (BRILLANCE, Kind::Basse) => "Basse : à gauche, un sub rond ; à droite, une basse qui perce dans le mix.",
        (PUNCH, Kind::Kick) => "Kick : à droite, la chute de hauteur au départ est plus marquée, ça tape plus.",
        (PUNCH, Kind::Nappe) => "Nappe : à gauche, le son monte doucement (attaque lente), typique des nappes.",
        (LONGUEUR, Kind::Kick) => "Kick : court pour la techno serrée, long pour un kick qui sonne comme une basse.",
        (LONGUEUR, Kind::Hat) => "Hat : court = fermé, long = ouvert.",
        (LONGUEUR, Kind::Basse) => "Basse : court pour une basse rebondissante, long pour une basse tenue.",
        (GRAS, Kind::Kick) | (GRAS, Kind::Basse) => "Sature avec modération : trop de grave saturé brouille le mix.",
        (LARGEUR, Kind::Kick) | (LARGEUR, Kind::Basse) => "Si le son part en mono, le grave reste mono (jusqu'à 120 Hz) : seul le haut s'élargit (règle de base du mix club).",
        (MOUVEMENT, Kind::Nappe) => "Nappe : le filtre respire sur 2 mesures.",
        _ => "",
    };
    if tip.is_empty() { base.to_string() } else { format!("{base}\n\n{tip}") }
}

const ID_COMP: u32 = 9001;
const ID_DIST: u32 = 9002;
const ID_EQ: u32 = 9003;
const ID_CHORUS: u32 = 9004;
const ID_UTIL: u32 = 9005;
const LFO_MOUV: u8 = 7;
const EPS: f32 = 1e-4;

/// Même son (ignore nom et catégorie).
pub fn same_sound(a: &Patch, b: &Patch) -> bool {
    a.p == b.p && a.mods == b.mods && a.fx == b.fx && a.table_refs == b.table_refs && a.sample_refs == b.sample_refs && a.lfo_draw == b.lfo_draw
}

fn t(knob: f32) -> f32 {
    (knob * 2.0 - 1.0).clamp(-1.0, 1.0)
}

fn set(p: &mut Patch, id: &str, v: f32) {
    let i = pid(id);
    p.p[i] = v.clamp(PARAMS[i].min, PARAMS[i].max);
}

fn get(p: &Patch, id: &str) -> f32 {
    p.p[pid(id)]
}

pub const ENV_FIELDS: [&str; 4] = ["attack", "decay", "sustain", "release"];

/// Transformation (multiplicateur, ajout) appliquée par Punch/Longueur à l'enveloppe d'ampli
/// (env1) : attaque, decay, sustain, release. Inversible pour que l'enveloppe se règle à la main.
fn env1_xform(knobs: &[f32; N]) -> [(f32, f32); 4] {
    let tp = t(knobs[PUNCH]);
    let tl = t(knobs[LONGUEUR]);
    [
        (0.25f32.powf(tp), 0.03 * (-tp).max(0.0)),
        (3f32.powf(tl), 0.0),
        (1.0 - (-tl).max(0.0), 0.0),
        (3f32.powf(tl), 0.0),
    ]
}

/// Emplacement d'effet du mode Simple ; `init` règle son caractère à la création seulement.
/// Ensuite chaque bouton ajoute un ÉCART à la valeur présente (qui peut venir d'un son déjà
/// retouché puis enregistré) : pas de saut quand on reprend un son retouché.
fn fx_slot(p: &mut Patch, id: u32, kind: FxType, init: impl FnOnce(&mut FxSlot)) -> &mut FxSlot {
    if let Some(i) = p.fx.iter().position(|f| f.id == id) {
        return &mut p.fx[i];
    }
    let mut f = FxSlot::new(kind, id);
    init(&mut f);
    p.fx.push(f);
    p.fx.last_mut().unwrap()
}

fn fget(f: &FxSlot, id: &str) -> f32 {
    f.p[f.kind.param_index(id)]
}

fn fadd(f: &mut FxSlot, id: &str, d: f32) {
    let v = fget(f, id) + d;
    fset(f, id, v);
}

fn eq_init(f: &mut FxSlot) {
    fset(f, "ltype", 0.0);
    fset(f, "lgain", 0.0);
    fset(f, "htype", 0.0);
    fset(f, "hfreq", 4000.0);
    fset(f, "hgain", 0.0);
}

fn fset(f: &mut FxSlot, id: &str, v: f32) {
    let i = f.kind.param_index(id);
    let d = &f.kind.params()[i];
    f.p[i] = v.clamp(d.min, d.max);
}

fn is_lp(ty: f32) -> bool {
    matches!(ty as usize, 0 | 1 | 9 | 10 | 11 | 16)
}

const SOURCES: [&str; 5] = ["A", "B", "C", "sub", "noise"];

/// Le filtre `f` (« filt1 » / « filt2 ») reçoit au moins une source allumée.
fn receives(p: &Patch, f: &str) -> bool {
    let ok = |route: usize| match f {
        "filt1" => route == 0 || route == 2,
        // en série, la sortie du filtre 1 passe aussi dans le filtre 2
        _ => route == 1 || route == 2 || (get(p, "filt.routing") < 0.5 && get(p, "filt1.on") > 0.5 && route == 0),
    };
    SOURCES.iter().any(|s| {
        get(p, &format!("{s}.on")) > 0.5 && ok(get(p, &format!("{s}.route")) as usize)
    })
}

/// Filtre passe-bas allumé et utilisé : c'est lui que Brillance, Gras et Mouvement règlent.
fn tone_filter(p: &Patch) -> Option<&'static str> {
    ["filt1", "filt2"].into_iter().find(|f| get(p, &format!("{f}.on")) > 0.5 && is_lp(get(p, &format!("{f}.type"))) && receives(p, f))
}

/// Trouve ou installe un filtre de timbre transparent (LP 12 à 20 kHz) sur un filtre libre,
/// sans jamais écraser un filtre déjà utilisé (ex. le passe-haut du clic d'un kick).
fn ensure_tone_filter(orig: &mut Patch) -> Option<&'static str> {
    if let Some(f) = tone_filter(orig) {
        return Some(f);
    }
    let mut q = orig.clone();
    let p = &mut q;
    let (f, route) = if get(p, "filt1.on") < 0.5 {
        ("filt1", 0.0)
    } else if get(p, "filt2.on") < 0.5 {
        ("filt2", 1.0)
    } else {
        return None;
    };
    set(p, &format!("{f}.on"), 1.0);
    set(p, &format!("{f}.type"), 0.0);
    set(p, &format!("{f}.cutoff"), 20000.0);
    set(p, &format!("{f}.res"), 0.0);
    set(p, &format!("{f}.drive"), 0.0);
    set(p, &format!("{f}.kt"), 0.0);
    set(p, &format!("{f}.mix"), 1.0);
    set(p, &format!("{f}.level"), 1.0);
    // les sources en direct passent par ce filtre ; celles déjà filtrées ne bougent pas
    for s in SOURCES {
        if get(p, &format!("{s}.route")) as usize == 3 {
            set(p, &format!("{s}.route"), route);
        }
    }
    if !receives(p, f) {
        return None; // rien ne passerait par ce filtre : on ne touche à rien
    }
    *orig = q;
    Some(f)
}

fn is_mouv_row(m: &ModRow) -> bool {
    m.src == ModSrc::Lfo(LFO_MOUV)
}

/// Ajoute `amt` à la ligne LFO du mode Simple vers `dst` (créée à zéro si absente).
fn set_mouv_row(p: &mut Patch, dst: usize, amt: f32) {
    match p.mods.iter_mut().find(|m| is_mouv_row(m) && m.dst == ModDst::Param(dst)) {
        Some(m) => m.amt = (m.amt + amt).clamp(-1.0, 1.0),
        None => p.mods.push(ModRow { src: ModSrc::Lfo(LFO_MOUV), dst: ModDst::Param(dst), amt, bipolar: false, aux: None, curve: 0.0, bypass: false }),
    }
}

/// Calcule le patch obtenu à partir de la base et des 6 boutons.
pub fn apply(base: &Patch, knobs: &[f32; N], kind: Kind) -> Patch {
    let mut p = base.clone();

    // --- Brillance ---
    let tb = t(knobs[BRILLANCE]);
    if tb.abs() > EPS {
        if let Some(f) = tone_filter(&p) {
            let id = format!("{f}.cutoff");
            let c = get(&p, &id);
            set(&mut p, &id, c * 2f32.powf(3.0 * tb));
        } else if tb < 0.0 {
            if let Some(f) = ensure_tone_filter(&mut p) {
                set(&mut p, &format!("{f}.cutoff"), 20000.0 * 2f32.powf(4.0 * tb));
            } else {
                // aucun filtre libre : passe-bas de l'égaliseur
                fx_slot(&mut p, ID_EQ, FxType::Eq, |f| {
                    eq_init(f);
                    fset(f, "htype", 2.0);
                    fset(f, "hfreq", 20000.0);
                    fset(f, "hq", 0.7);
                });
            }
        } else {
            fx_slot(&mut p, ID_EQ, FxType::Eq, eq_init);
        }
        if let Some(f) = p.fx.iter_mut().find(|f| f.id == ID_EQ) {
            if fget(f, "htype") as usize == 2 {
                // passe-bas de l'égaliseur : il s'ouvre ou se ferme
                let v = fget(f, "hfreq") * 2f32.powf(4.0 * tb);
                fset(f, "hfreq", v);
            } else if tb > 0.0 || fget(f, "hgain") > 0.0 {
                fadd(f, "hgain", 9.0 * tb);
            }
        }
    }

    // --- Punch ---
    let tp = t(knobs[PUNCH]);
    if tp.abs() > EPS {
        let k = 1.6f32.powf(tp);
        for m in p.mods.iter_mut() {
            if matches!(m.src, ModSrc::Env(e) if e > 0) && !is_mouv_row(m) {
                m.amt = (m.amt * k).clamp(-1.0, 1.0);
            }
        }
        // compresseur lent : il tasse le corps et laisse passer le transitoire
        if tp > 0.0 {
            fx_slot(&mut p, ID_COMP, FxType::Comp, |f| {
                fset(f, "threshold", -24.0);
                fset(f, "ratio", 4.0);
                fset(f, "attack", 25.0);
                fset(f, "release", 90.0);
                fset(f, "gain", 4.0);
                fset(f, "mix", 0.0);
            });
        }
        if let Some(f) = p.fx.iter_mut().find(|f| f.id == ID_COMP) {
            fadd(f, "mix", tp);
        }
    }

    // --- Punch + Longueur : enveloppe d'ampli ---
    let xf = env1_xform(knobs);
    for (j, field) in ENV_FIELDS.iter().enumerate() {
        let id = format!("env1.{field}");
        let v = get(base, &id) * xf[j].0 + xf[j].1;
        set(&mut p, &id, v);
    }

    // --- Gras ---
    let tg = t(knobs[GRAS]);
    if tg.abs() > EPS && available(GRAS, kind) {
        let mut had = false;
        for f in p.fx.iter_mut().filter(|f| f.kind == FxType::Distortion && f.id != ID_DIST) {
            let i = f.kind.param_index("drive");
            let v = f.p[i] + 0.35 * tg;
            fset(f, "drive", v);
            had = true;
        }
        // pas d'effet Distortion ajouté : même à mix 0 il colore le son (saut au départ du centre) ;
        // la saturation du filtre, elle, est neutre à zéro
        if !had && tg > 0.0 {
            ensure_tone_filter(&mut p);
        }
        if let Some(f) = tone_filter(&p) {
            let id = format!("{f}.drive");
            let d = get(&p, &id);
            if tg > 0.0 || d > 0.0 {
                set(&mut p, &id, d + 0.6 * tg * tg.abs()); // départ en douceur
            }
        }
        let f = fx_slot(&mut p, ID_EQ, FxType::Eq, eq_init);
        if fget(f, "lgain").abs() < 1e-6 {
            // « épaisseur » : là où le corps du son se trouve
            fset(f, "ltype", 0.0);
            fset(f, "lfreq", if kind == Kind::Perc { 300.0 } else { 150.0 });
        }
        fadd(f, "lgain", 4.0 * tg);
    }

    // --- Largeur ---
    let tw = t(knobs[LARGEUR]);
    if tw.abs() > EPS {
        for o in ["A", "B", "C"] {
            if get(&p, &format!("{o}.on")) > 0.5 && get(&p, &format!("{o}.uni")) > 1.0 {
                let w = get(&p, &format!("{o}.width"));
                set(&mut p, &format!("{o}.width"), w + 0.5 * tw);
                let d = get(&p, &format!("{o}.detune"));
                set(&mut p, &format!("{o}.detune"), d * 1.4f32.powf(tw));
            }
        }
        if tw > 0.0 {
            fx_slot(&mut p, ID_CHORUS, FxType::Chorus, |f| {
                fset(f, "rate", 0.5);
                fset(f, "delay", 12.0);
                fset(f, "depth", 0.4);
                fset(f, "feedback", 0.1);
                fset(f, "lpf", 9000.0);
                fset(f, "mix", 0.0);
            });
        }
        if let Some(f) = p.fx.iter_mut().find(|f| f.id == ID_CHORUS) {
            fadd(f, "mix", 0.4 * tw);
        }
        // grave mono seulement si le son de départ est mono (sinon la bascule change déjà le son)
        let mono_src = ["A", "B", "C"].iter().all(|o| get(base, &format!("{o}.on")) < 0.5 || get(base, &format!("{o}.uni")) <= 1.0)
            && !base.fx.iter().any(|f| matches!(f.kind, FxType::Chorus | FxType::Hyper | FxType::Flanger | FxType::Phaser | FxType::Reverb | FxType::Delay));
        let low = kind.low_end() && mono_src;
        let created = !p.fx.iter().any(|f| f.id == ID_UTIL);
        let f = fx_slot(&mut p, ID_UTIL, FxType::Utility, |f| {
            fset(f, "dc", 0.0); // le filtre DC colore le grave : neutre d'abord
            fset(f, "width", 1.0);
        });
        fadd(f, "width", tw);
        if low && tw > 0.0 && created {
            // grave mono qui monte avec la largeur (40 Hz -> 120 Hz) : pas de bascule brutale
            fset(f, "monobass", 1.0);
            fset(f, "monofreq", 40.0 + 80.0 * tw);
        }
    }

    // --- Mouvement ---
    let tm = t(knobs[MOUVEMENT]);
    if tm.abs() > EPS && available(MOUVEMENT, kind) {
        if tm > 0.0 {
            if let Some(f) = ensure_tone_filter(&mut p) {
                if !p.mods.iter().any(is_mouv_row) {
                    let li = LFO_MOUV as usize + 1;
                    set(&mut p, &format!("lfo{li}.shape"), 0.0);
                    // libre : sinon chaque coup repartirait au même point et tous les coups seraient identiques
                    set(&mut p, &format!("lfo{li}.mode"), 1.0);
                    // 3 = 2 mesures, 5 = 1/2, 8 = 1/4
                    set(&mut p, &format!("lfo{li}.sync"), match kind {
                        Kind::Nappe => 3.0,
                        Kind::Lead | Kind::Basse | Kind::Stab => 5.0,
                        _ => 8.0,
                    });
                }
                set_mouv_row(&mut p, pid(&format!("{f}.cutoff")), -0.35 * tm);
                // grave presque sinusoïdal (808, sub) : un filtre qui bouge ne s'entend pas,
                // la saturation du filtre qui respire, si (elle crée des harmoniques)
                if kind.low_end() {
                    set_mouv_row(&mut p, pid(&format!("{f}.drive")), 0.6 * tm);
                }
            }
        } else {
            for m in p.mods.iter_mut().filter(|m| matches!(m.src, ModSrc::Lfo(_))) {
                m.amt *= 1.0 + tm;
            }
        }
    }
    p
}

/// État du mode Simple pour le patch en cours.
#[derive(Clone)]
pub struct Simple {
    pub base: Patch,
    pub knobs: [f32; N],
    pub applied: Patch,
}

impl Simple {
    pub fn new(p: &Patch) -> Simple {
        Simple { base: p.clone(), knobs: [0.5; N], applied: p.clone() }
    }
    /// Le patch n'a pas été modifié ailleurs depuis le dernier réglage Simple.
    pub fn valid_for(&self, p: &Patch) -> bool {
        same_sound(&self.applied, p)
    }
    fn result(&mut self, kind: Kind, cur: &Patch) -> Patch {
        let mut r = apply(&self.base, &self.knobs, kind);
        r.name = cur.name.clone();
        r.category = cur.category.clone();
        self.applied = r.clone();
        r
    }
    pub fn set_knob(&mut self, i: usize, v: f32, kind: Kind, cur: &Patch) -> Patch {
        self.knobs[i] = v.clamp(0.0, 1.0);
        self.result(kind, cur)
    }
    /// Règle un paramètre d'enveloppe à la valeur ENTENDUE `v` (env 1 : inverse Punch/Longueur).
    pub fn set_env(&mut self, env: usize, field: usize, v: f32, kind: Kind, cur: &Patch) -> Patch {
        let id = format!("env{}.{}", env + 1, ENV_FIELDS[field]);
        let b = if env == 0 {
            let (mul, add) = env1_xform(&self.knobs)[field];
            if mul.abs() < 1e-6 { v } else { (v - add) / mul }
        } else {
            v
        };
        set(&mut self.base, &id, b);
        self.result(kind, cur)
    }
}

/// Enveloppe qui module autre chose que le volume (filtre, hauteur) : la première trouvée.
pub fn second_env(p: &Patch) -> Option<(usize, String)> {
    for m in &p.mods {
        if let (ModSrc::Env(e), ModDst::Param(i)) = (m.src, &m.dst) {
            if e > 0 && m.amt != 0.0 && !m.bypass {
                let id = &PARAMS[*i].id;
                let what = if id.ends_with("cutoff") {
                    "filtre"
                } else if id.ends_with("coarse") || id.ends_with("fine") || id.ends_with("semi") {
                    "hauteur"
                } else {
                    "modulation"
                };
                return Some((e as usize, what.to_string()));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::patch::PatchFile;
    use crate::dsp::synth::render_note;

    fn lib_patch(prefix: &str) -> Option<Patch> {
        let dir = crate::util::library_dir();
        let e = std::fs::read_dir(&dir).ok()?.flatten().find(|e| e.file_name().to_string_lossy().starts_with(prefix))?;
        let s = std::fs::read_to_string(e.path().join("preset.json")).ok()?;
        let f: PatchFile = serde_json::from_str(&s).ok()?;
        Some(Patch::from_file(&f, Some(&e.path())).0)
    }

    /// Patchs de test : bibliothèque de Fayçal si présente, sinon presets d'usine.
    pub(super) fn cas() -> Vec<(String, Patch)> {
        let mut v = Vec::new();
        for n in ["808 Sub Long", "808 Kick Rond", "808 Hat Fermé", "Recette Acid Phuture", "NW Nappe Nachtwasser"] {
            if let Some(p) = lib_patch(n) {
                v.push((n.to_string(), p));
            }
        }
        for p in crate::dsp::patch::factory_presets() {
            v.push((format!("usine {}", p.name), p));
        }
        v
    }

    pub(super) fn render(p: &Patch) -> (Vec<f32>, Vec<f32>) {
        let mut p = p.clone();
        for o in ["A", "B", "C"] {
            set(&mut p, &format!("{o}.rand"), 0.0);
        }
        render_note(&p, 44100.0, 48, 1.0, 0.8, 4.0, 125.0)
    }

    pub(super) fn centroid(l: &[f32]) -> f32 {
        // fenêtre autour du passage le plus fort (une nappe à attaque lente est presque muette au début)
        let env = rms_env(l);
        let loud = env.iter().enumerate().fold((0, 0.0f32), |a, (i, v)| if *v > a.1 { (i, *v) } else { a }).0;
        let start = (loud * 441).saturating_sub(4096).min(l.len().saturating_sub(1 << 14));
        let l = &l[start..];
        let n = l.len().min(1 << 14);
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        // DFT grossière sur 256 bandes (pas besoin de précision, seulement du sens)
        for k in 1..256 {
            let f = k as f64 * 44100.0 / 2.0 / 256.0;
            let w = 2.0 * std::f64::consts::PI * f / 44100.0;
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (i, x) in l[..n].iter().enumerate() {
                re += *x as f64 * (w * i as f64).cos();
                im += *x as f64 * (w * i as f64).sin();
            }
            let m = (re * re + im * im).sqrt();
            num += m * f;
            den += m;
        }
        (num / den.max(1e-12)) as f32
    }

    fn length_s(l: &[f32]) -> f32 {
        let pk = l.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let thr = pk * 0.03; // −30 dB (au-delà, la réverb domine)
        let last = l.iter().rposition(|x| x.abs() > thr).unwrap_or(0);
        last as f32 / 44100.0
    }

    /// Écart relatif entre deux rendus, au meilleur recalage (les effets suréchantillonnés ont une latence).
    fn rel_diff(a: &[f32], b: &[f32]) -> f32 {
        let e: f32 = a.iter().map(|x| x * x).sum::<f32>().max(1e-9);
        (0..256)
            .map(|lag| {
                let len = a.len().min(b.len().saturating_sub(lag));
                let d: f32 = a[..len].iter().zip(&b[lag..lag + len]).map(|(x, y)| (x - y) * (x - y)).sum();
                d / e
            })
            .fold(f32::MAX, f32::min)
    }

    /// Coupe ce qui précède le début du son (latence des effets suréchantillonnés).
    fn onset(l: &[f32]) -> &[f32] {
        let pk = l.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        let i = l.iter().position(|x| x.abs() > pk * 0.01).unwrap_or(0);
        &l[i..]
    }

    /// Volume efficace par tranches de 10 ms.
    fn rms_env(l: &[f32]) -> Vec<f32> {
        l.chunks(441).map(|c| (c.iter().map(|x| x * x).sum::<f32>() / c.len() as f32).sqrt()).collect()
    }

    fn side_energy(l: &[f32], r: &[f32]) -> f32 {
        l.iter().zip(r).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() / l.iter().map(|a| a * a).sum::<f32>().max(1e-12)
    }

    #[test]
    fn centre_neutre() {
        for (n, p) in cas() {
            let kind = Kind::from_category(&p.category);
            let r = apply(&p, &[0.5; N], kind);
            assert!(same_sound(&r, &p), "{n} : le centre doit rendre le son d'origine");
        }
    }

    #[test]
    fn continuite_au_centre() {
        for (n, p) in cas() {
            let kind = Kind::from_category(&p.category);
            let (l0, _) = render(&p);
            // son à éléments aléatoires (bruit, S&H, LFO libres…) : deux rendus du même patch diffèrent déjà
            let (lb, _) = render(&p);
            let bruit = (centroid(&lb) / centroid(&l0) - 1.0).abs();
            if bruit > 0.01 {
                println!("{n} : rendu non déterministe ({bruit:.3}), contrôle de continuité sauté");
                continue;
            }
            for i in (0..N).filter(|i| available(*i, kind)) {
                let mut k = [0.5; N];
                k[i] = 0.502; // un vrai saut (élément ajouté d'un coup) se voit même à ce pas
                let (l1, _) = render(&apply(&p, &k, kind));
                // à l'oreille : enveloppe de volume et timbre (la phase peut bouger sans que ça s'entende)
                // attaque (100 premières ms) trame par trame + volume global : un battement d'unisson
                // décalé change l'enveloppe fine sans que ce soit un saut
                let (e0, e1) = (rms_env(onset(&l0)), rms_env(onset(&l1)));
                let len = e0.len().min(e1.len()).min(10);
                let tot = |l: &[f32]| l.iter().map(|x| x * x).sum::<f32>().sqrt();
                let g = (tot(&l1) / tot(&l0).max(1e-9) - 1.0).abs();
                assert!(g < 0.05, "{n} / {} : saut de volume global ({g:.3})", NAMES[i]);
                let num: f32 = (0..len).map(|j| (e0[j] - e1[j]).abs()).sum();
                let den: f32 = e0[..len].iter().sum::<f32>().max(1e-9);
                let (c0, c1) = (centroid(&l0), centroid(&l1));
                // Gras : la saturation du filtre de Forge s'enclenche d'un coup au-dessus de 0 (tanh),
                // petit tassement des crêtes (~0,3 dB) accepté
                let tol = if i == GRAS || (i == MOUVEMENT && kind.low_end()) { 0.1 } else { 0.05 };
                assert!(num / den < tol, "{n} / {} : saut de volume au départ du centre ({:.3})", NAMES[i], num / den);
                assert!((c1 / c0 - 1.0).abs() < 0.05, "{n} / {} : saut de timbre au départ du centre ({c0} → {c1})", NAMES[i]);
            }
        }
    }

    /// Son déjà retouché en Simple puis repris (enregistré, passé en Expert, annulé) :
    /// aucun bouton ne doit sauter, dans un sens ou dans l'autre.
    #[test]
    fn reprise_d_un_son_retouche() {
        for (n, p0) in cas() {
            let kind = Kind::from_category(&p0.category);
            let p = apply(&p0, &[0.8, 0.8, 0.5, 0.8, 0.8, 0.8], kind);
            assert!(same_sound(&apply(&p, &[0.5; N], kind), &p), "{n} : centre de la reprise");
            let (l0, _) = render(&p);
            let (lb, _) = render(&p);
            if (centroid(&lb) / centroid(&l0) - 1.0).abs() > 0.01 {
                continue;
            }
            for i in (0..N).filter(|i| available(*i, kind)) {
                for v in [0.502f32, 0.498] {
                    let mut k = [0.5; N];
                    k[i] = v;
                    let (l1, _) = render(&apply(&p, &k, kind));
                    let tot = |l: &[f32]| l.iter().map(|x| x * x).sum::<f32>().sqrt();
                    let g = (tot(&l1) / tot(&l0).max(1e-9) - 1.0).abs();
                    let c = (centroid(&l1) / centroid(&l0) - 1.0).abs();
                    let tol = if i == GRAS || (i == MOUVEMENT && kind.low_end()) { 0.1 } else { 0.05 };
                    assert!(g < tol && c < 0.05, "{n} retouché / {} à {v} : saut (volume {g:.3}, timbre {c:.3})", NAMES[i]);
                }
            }
        }
    }

    #[test]
    fn chaque_bouton_agit() {
        for (n, p) in cas() {
            let kind = Kind::from_category(&p.category);
            let at = |i: usize, v: f32| {
                let mut k = [0.5; N];
                k[i] = v;
                render(&apply(&p, &k, kind))
            };
            let (b0, _) = at(BRILLANCE, 0.0);
            let (b1, _) = at(BRILLANCE, 1.0);
            assert!(centroid(&b1) > centroid(&b0) * 1.15, "{n} : Brillance sans effet ({} → {})", centroid(&b0), centroid(&b1));
            // durée du son lui-même : sans les échos et la réverb
            let sec = |v: f32| {
                let mut k = [0.5; N];
                k[LONGUEUR] = v;
                let mut q = apply(&p, &k, kind);
                q.fx.retain(|f| !matches!(f.kind, FxType::Delay | FxType::Reverb));
                render(&q)
            };
            let (l0, _) = sec(0.0);
            let (l1, _) = sec(1.0);
            assert!(length_s(&l1) > length_s(&l0) * 1.2, "{n} : Longueur sans effet ({} → {})", length_s(&l0), length_s(&l1));
            let (wl0, wr0) = at(LARGEUR, 0.0);
            let (wl1, wr1) = at(LARGEUR, 1.0);
            assert!(side_energy(&wl1, &wr1) > side_energy(&wl0, &wr0) + 0.01, "{n} : Largeur sans effet");
            for i in [PUNCH, GRAS, MOUVEMENT].into_iter().filter(|i| available(*i, kind)) {
                let (a, _) = at(i, 0.0);
                let (b, _) = at(i, 1.0);
                let d = rel_diff(&a, &b).min(rel_diff(&b, &a));
                assert!(d > 0.02, "{n} : {} sans effet ({d:.4})", NAMES[i]);
            }
        }
    }

    #[test]
    fn enveloppe_aller_retour() {
        let p = Patch::default();
        let kind = Kind::Lead;
        let mut s = Simple::new(&p);
        let cur = s.set_knob(LONGUEUR, 0.8, kind, &p);
        let cur = s.set_env(0, 1, 0.5, kind, &cur);
        assert!((cur.p[pid("env1.decay")] - 0.5).abs() < 1e-4, "la valeur entendue doit être celle réglée");
        let cur = s.set_knob(LONGUEUR, 0.5, kind, &cur);
        let attendu = 0.5 / 3f32.powf(0.6);
        assert!((cur.p[pid("env1.decay")] - attendu).abs() < 1e-4);
        assert!(s.valid_for(&cur));
        let mut autre = cur.clone();
        autre.name = "renommé".into();
        assert!(s.valid_for(&autre), "renommer ne doit pas recentrer");
        autre.p[pid("filt1.res")] = 0.9;
        assert!(!s.valid_for(&autre));
    }
}

