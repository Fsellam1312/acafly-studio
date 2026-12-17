//! Bibliothèque d'instruments : un dossier par instrument (meta.json, preset.json, son.wav).

use crate::dsp::patch::{Patch, TableRef};
use crate::dsp::synth::render_note;
use crate::util;
use crate::wav::{self, Depth};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CATEGORIES: &[&str] = &[
    "Kick", "Snare", "Clap", "Hat", "Perc", "Bass", "Lead", "Synth", "Pad", "Pluck", "Keys", "Arp", "Acoustique", "Loop", "FX", "Autre",
];
pub const LIB_SR: u32 = 44100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibKind {
    /// échantillon joué sur un pad de kit
    OneShot,
    /// preset rejoué note par note par le synthé
    Instrument,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibItem {
    pub id: String,
    pub name: String,
    pub category: String,
    pub kind: LibKind,
    pub created: u64,
    pub note: u8,
    /// étiquettes de tri (court/long, sombre/brillant, kit…)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// montré dans la vue « Essentiels » (sélection courte par catégorie, et les sons créés dans Forge)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub essential: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fav: bool,
    #[serde(skip)]
    pub dir: PathBuf,
}

/// Vue de la bibliothèque : une sélection courte par défaut, pour ne pas noyer dans les sons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LibView {
    #[default]
    Essentiels,
    Favoris,
    Tout,
}

/// Catégorie d'affichage : une catégorie inconnue tombe dans « Autre ».
pub fn shown_category(it: &LibItem) -> &str {
    if CATEGORIES.contains(&it.category.as_str()) { &it.category } else { "Autre" }
}

/// Filtre commun à l'onglet Bibliothèque, au panneau SONS et aux menus.
pub fn visible(it: &LibItem, view: LibView, cat: Option<&str>, tags: &[String], text: &str) -> bool {
    let in_view = match view {
        LibView::Essentiels => it.essential || it.fav,
        LibView::Favoris => it.fav,
        LibView::Tout => true,
    };
    // une recherche fouille toute la bibliothèque
    let text = text.trim().to_lowercase();
    if !text.is_empty() {
        let hit = it.name.to_lowercase().contains(&text)
            || it.category.to_lowercase().contains(&text)
            || it.tags.iter().any(|t| t.to_lowercase().contains(&text));
        if !hit || (view == LibView::Favoris && !it.fav) {
            return false;
        }
    } else if !in_view {
        return false;
    }
    cat.map_or(true, |c| shown_category(it) == c) && tags.iter().all(|t| it.tags.contains(t))
}
impl LibItem {
    pub fn wav(&self) -> PathBuf {
        self.dir.join("son.wav")
    }
    pub fn preset(&self) -> PathBuf {
        self.dir.join("preset.json")
    }
}

pub struct SaveOptions {
    pub name: String,
    pub category: String,
    pub kind: LibKind,
    pub note: u8,
    pub vel: f32,
    pub hold_ms: f32,
    pub normalize: bool,
    pub bpm: f32,
}

pub fn list() -> Vec<LibItem> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(util::library_dir()) {
        for e in rd.flatten() {
            let dir = e.path();
            if let Ok(s) = std::fs::read_to_string(dir.join("meta.json")) {
                if let Ok(mut it) = serde_json::from_str::<LibItem>(&s) {
                    it.dir = dir;
                    v.push(it);
                }
            }
        }
    }
    v.sort_by(|a, b| b.created.cmp(&a.created));
    v
}

/// Copie les fichiers externes du preset (tables, samples) dans `dir` et rend les références relatives.
pub fn localize_patch(patch: &Patch, dir: &Path) -> Patch {
    let mut p = patch.clone();
    let copy = |src: &str| -> Option<String> {
        let sp = PathBuf::from(src);
        let name = sp.file_name()?.to_string_lossy().to_string();
        let dst = dir.join(&name);
        if sp != dst && std::fs::copy(&sp, &dst).is_err() {
            return None;
        }
        Some(name)
    };
    for i in 0..3 {
        if let TableRef::File(s) = &p.table_refs[i] {
            if let Some(n) = copy(s) {
                p.table_refs[i] = TableRef::File(n);
            }
        }
        if let Some(s) = p.sample_refs[i].clone() {
            if let Some(n) = copy(&s) {
                p.sample_refs[i] = Some(n);
            }
        }
    }
    p
}

pub fn save(patch: &Patch, opt: &SaveOptions) -> Result<LibItem, String> {
    save_to(&util::library_dir(), patch, opt)
}

/// Comme `save`, dans une bibliothèque donnée (préparation d'import).
pub fn save_to(root: &Path, patch: &Patch, opt: &SaveOptions) -> Result<LibItem, String> {
    let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let id = format!("{created:x}");
    let dir = root.join(format!("{} ({})", util::safe_name(&opt.name), &id[id.len().saturating_sub(5)..]));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // rendu de la note
    let hold = if opt.kind == LibKind::OneShot { opt.hold_ms / 1000.0 } else { 2.0 };
    let (mut l, mut r) = render_note(patch, LIB_SR as f32, opt.note, opt.vel, hold, 10.0, opt.bpm);
    if l.is_empty() {
        return Err("le son est silencieux".into());
    }
    let pk = wav::peak(&l, &r);
    if opt.normalize && pk > 1e-6 {
        let g = 10f32.powf(-1.0 / 20.0) / pk; // −1 dBFS
        l.iter_mut().for_each(|x| *x *= g);
        r.iter_mut().for_each(|x| *x *= g);
    }
    wav::write(&dir.join("son.wav"), &l, &r, LIB_SR, Depth::I24)?;
    let mut p = localize_patch(patch, &dir);
    p.name = opt.name.clone();
    p.category = opt.category.clone();
    p.save(&dir.join("preset.json"))?;
    let item = LibItem { id, name: opt.name.clone(), category: opt.category.clone(), kind: opt.kind, created, note: opt.note, tags: Vec::new(), essential: true, fav: false, dir: dir.clone() };
    write_meta(&item)?;
    Ok(item)
}

pub fn write_meta(item: &LibItem) -> Result<(), String> {
    let json = serde_json::to_string_pretty(item).map_err(|e| e.to_string())?;
    util::write_atomic(&item.dir.join("meta.json"), json.as_bytes())
}

/// Remplace le preset d'un instrument existant (« Mettre à jour la bibliothèque »).
pub fn update(item: &LibItem, patch: &Patch, bpm: f32) -> Result<(), String> {
    let hold = if item.kind == LibKind::OneShot { 0.15 } else { 2.0 };
    let (l, r) = render_note(patch, LIB_SR as f32, item.note, 1.0, hold, 10.0, bpm);
    if !l.is_empty() {
        wav::write(&item.wav(), &l, &r, LIB_SR, Depth::I24)?;
    }
    let mut p = localize_patch(patch, &item.dir);
    p.name = item.name.clone();
    p.category = item.category.clone();
    p.save(&item.preset())
}

pub fn delete(item: &LibItem) -> Result<(), String> {
    std::fs::remove_dir_all(&item.dir).map_err(|e| e.to_string())
}

/// Déplace un son dans Library\_corbeille (restaurable) ; renvoie son nouveau dossier.
pub fn trash(item: &LibItem) -> Result<PathBuf, String> {
    let bin = util::library_dir().join("_corbeille");
    std::fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let name = item.dir.file_name().ok_or("dossier invalide")?;
    let dst = bin.join(name);
    if dst.exists() {
        std::fs::remove_dir_all(&dst).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&item.dir, &dst).map_err(|e| e.to_string())?;
    Ok(dst)
}

pub fn restore(orig: &Path, trashed: &Path) -> Result<(), String> {
    if orig.exists() {
        return Err("un son porte déjà ce nom".into());
    }
    std::fs::rename(trashed, orig).map_err(|e| e.to_string())
}

/// Premier lancement : remplit la bibliothèque avec des sons rendus par Forge.
pub fn ensure_factory() {
    if !list().is_empty() {
        return;
    }
    for p in crate::dsp::patch::factory_presets() {
        let one_shot = matches!(p.category.as_str(), "Kick" | "Snare" | "Hat" | "Clap" | "Perc");
        let note = if p.category == "Kick" { 36 } else { 60 };
        let opt = SaveOptions {
            name: p.name.clone(),
            category: p.category.clone(),
            kind: if one_shot { LibKind::OneShot } else { LibKind::Instrument },
            note: if one_shot { note } else { 48 },
            vel: 1.0,
            hold_ms: 120.0,
            normalize: one_shot,
            bpm: 124.0,
        };
        if let Err(e) = save(&p, &opt) {
            util::log(&format!("bibliothèque d'usine : {e}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(3)); // ids distincts
    }
}

/// Import d'un pack de sons généré hors appli (spec JSON). Lancé à la main :
/// `ACAFLY_PACK=chemin\spec.json cargo test --release importer_pack -- --ignored`
#[cfg(test)]
mod pack {
    use super::*;
    use crate::dsp::patch::PatchFile;

    #[derive(Deserialize)]
    struct Entry {
        name: String,
        category: String,
        kind: LibKind,
        note: u8,
        /// WAV d'origine d'un one-shot : copié tel quel en son.wav (stéréo intacte)
        #[serde(default)]
        wav: Option<String>,
        preset: PatchFile,
        #[serde(default)]
        hold_ms: Option<f32>,
        /// tempo de référence du son (synchro des LFO/délais au rendu)
        #[serde(default)]
        bpm: Option<f32>,
    }

    #[derive(Deserialize)]
    struct RenderJob {
        preset: String,
        out: String,
        note: u8,
        hold_ms: f32,
        #[serde(default = "un")]
        vel: f32,
        #[serde(default = "bpm_def")]
        bpm: f32,
    }
    fn un() -> f32 {
        1.0
    }
    fn bpm_def() -> f32 {
        160.0
    }

    /// Rendu hors appli de presets Forge (analyse par synthèse), sans toucher à la bibliothèque :
    /// `ACAFLY_RENDER=chemin\jobs.json cargo test --release rendre_presets -- --ignored`
    #[test]
    #[ignore]
    fn rendre_presets() {
        let jobs_path = std::env::var("ACAFLY_RENDER").expect("ACAFLY_RENDER");
        let base = Path::new(&jobs_path).parent().unwrap().to_path_buf();
        let jobs: Vec<RenderJob> = serde_json::from_str(&std::fs::read_to_string(&jobs_path).unwrap()).unwrap();
        for j in jobs {
            let f: PatchFile = serde_json::from_str(&std::fs::read_to_string(base.join(&j.preset)).unwrap()).unwrap();
            for k in f.p.keys() {
                assert!(crate::params::PARAMS.iter().any(|d| &d.id == k), "{} : paramètre inconnu {k}", j.preset);
            }
            for fx in &f.fx {
                for k in fx.p.keys() {
                    assert!(fx.kind.params().iter().any(|d| &d.id == k), "{} : paramètre d'effet inconnu {k}", j.preset);
                }
            }
            for m in &f.mods {
                assert!(crate::params::PARAMS.iter().any(|d| d.id == m.dst) || m.dst.starts_with("fx:"), "{} : destination inconnue {}", j.preset, m.dst);
            }
            let (patch, warn) = Patch::from_file(&f, Some(&base));
            assert!(warn.is_empty(), "{} : {warn:?}", j.preset);
            let (l, r) = render_note(&patch, LIB_SR as f32, j.note, j.vel, j.hold_ms / 1000.0, 4.0, j.bpm);
            wav::write(&base.join(&j.out), &l, &r, LIB_SR, Depth::F32).unwrap();
        }
    }

    /// Tri : rend chaque son d'une bibliothèque (dossier ACAFLY_TRI) dans le vrai moteur,
    /// à sa note et une octave en dessous/au-dessus, et écrit les WAV + un rapport dans ACAFLY_TRI_OUT.
    /// Ne modifie rien dans la bibliothèque.
    #[test]
    #[ignore]
    fn trier_bibliotheque() {
        let src = PathBuf::from(std::env::var("ACAFLY_TRI").expect("ACAFLY_TRI"));
        let out = PathBuf::from(std::env::var("ACAFLY_TRI_OUT").expect("ACAFLY_TRI_OUT"));
        std::fs::create_dir_all(&out).unwrap();
        let mut rapport = Vec::new();
        let mut dirs: Vec<_> = std::fs::read_dir(&src).unwrap().flatten().map(|e| e.path()).filter(|p| p.join("meta.json").exists()).collect();
        dirs.sort();
        for (n, dir) in dirs.iter().enumerate() {
            let nom = dir.file_name().unwrap().to_string_lossy().to_string();
            let mut it: LibItem = match std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|s| serde_json::from_str(&s).ok()) {
                Some(it) => it,
                None => {
                    rapport.push(serde_json::json!({"dir": nom, "erreur": "meta.json illisible"}));
                    continue;
                }
            };
            it.dir = dir.clone();
            let (patch, warn) = match Patch::load(&it.preset()) {
                Ok(x) => x,
                Err(e) => {
                    rapport.push(serde_json::json!({"dir": nom, "name": it.name, "erreur": format!("preset : {e}")}));
                    continue;
                }
            };
            let hold = if it.kind == LibKind::OneShot { 0.15 } else { 2.0 };
            let mut rendus = Vec::new();
            for (tag, dn) in [("0", 0i32), ("m12", -12), ("p12", 12)] {
                let note = (it.note as i32 + dn).clamp(0, 127) as u8;
                let f = format!("{n:04}_{tag}.wav");
                if out.join(&f).exists() {
                    // reprise après interruption : déjà rendu
                    rendus.push(serde_json::json!({"tag": tag, "note": note, "wav": f}));
                    continue;
                }
                let p = patch.clone();
                let res = std::panic::catch_unwind(move || render_note(&p, LIB_SR as f32, note, 1.0, hold, 10.0, 124.0));
                match res {
                    Ok((l, r)) => {
                        let f = format!("{n:04}_{tag}.wav");
                        if !l.is_empty() {
                            wav::write(&out.join(&f), &l, &r, LIB_SR, Depth::F32).unwrap();
                        }
                        rendus.push(serde_json::json!({"tag": tag, "note": note, "wav": if l.is_empty() { None } else { Some(f) }}));
                    }
                    Err(_) => rendus.push(serde_json::json!({"tag": tag, "note": note, "panique": true})),
                }
            }
            rapport.push(serde_json::json!({"dir": nom, "idx": n, "name": it.name, "category": it.category,
                "kind": it.kind, "note": it.note, "warn": warn, "rendus": rendus}));
            std::fs::write(out.join("rapport.json"), serde_json::to_string_pretty(&rapport).unwrap()).unwrap();
        }
        std::fs::write(out.join("rapport.json"), serde_json::to_string_pretty(&rapport).unwrap()).unwrap();
    }

    #[derive(Deserialize)]
    struct Prep {
        src: String,
        name: String,
        category: String,
        #[serde(default)]
        tags: Vec<String>,
        /// gain ajouté en fin de chaîne (Utility, filtre DC coupé)
        #[serde(default)]
        gain_db: f32,
        #[serde(default)]
        essential: bool,
    }

    fn item(name: &str, cat: &str, tags: &[&str], essential: bool, fav: bool) -> LibItem {
        LibItem {
            id: name.into(),
            name: name.into(),
            category: cat.into(),
            kind: LibKind::Instrument,
            created: 0,
            note: 48,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            essential,
            fav,
            dir: PathBuf::new(),
        }
    }

    #[test]
    fn vues_de_la_bibliotheque() {
        let a = item("Reese Sombre", "Bass", &["sombre"], true, false);
        let b = item("Acid", "Bass", &["brillant"], false, false);
        let c = item("Nappe", "Pad", &[], false, true);
        let d = item("Vieux", "Basse ancienne", &[], false, false);
        let v = |it: &LibItem, view, cat: Option<&str>, tags: &[String], t: &str| visible(it, view, cat, tags, t);
        // Essentiels = sélection + favoris
        assert!(v(&a, LibView::Essentiels, None, &[], "") && !v(&b, LibView::Essentiels, None, &[], "") && v(&c, LibView::Essentiels, None, &[], ""));
        assert!(!v(&a, LibView::Favoris, None, &[], "") && v(&c, LibView::Favoris, None, &[], ""));
        assert!(v(&b, LibView::Tout, None, &[], ""));
        // la recherche trouve aussi hors sélection, par nom ou étiquette
        assert!(v(&b, LibView::Essentiels, None, &[], "acid") && v(&b, LibView::Essentiels, None, &[], "brill"));
        assert!(!v(&b, LibView::Favoris, None, &[], "acid"));
        // catégorie et étiquettes
        assert!(v(&a, LibView::Tout, Some("Bass"), &["sombre".into()], "") && !v(&b, LibView::Tout, Some("Bass"), &["sombre".into()], ""));
        assert!(v(&d, LibView::Tout, Some("Autre"), &[], "") && !v(&d, LibView::Tout, Some("Bass"), &[], ""));
        // un ancien meta.json sans les nouveaux champs se lit encore
        let old: LibItem = serde_json::from_str(r#"{"id":"1","name":"x","category":"Kick","kind":"OneShot","created":1,"note":36}"#).unwrap();
        assert!(!old.essential && !old.fav && old.tags.is_empty());
    }

    /// Préparation d'import : ACAFLY_PREP=spec.json (liste de Prep), ACAFLY_PREP_OUT=bibliothèque cible.
    /// Gain corrigé dans le preset, aperçu son.wav re-rendu par le moteur (ce qui jouera dans Grid).
    #[test]
    #[ignore]
    fn preparer_import() {
        let spec = std::env::var("ACAFLY_PREP").expect("ACAFLY_PREP");
        let root = PathBuf::from(std::env::var("ACAFLY_PREP_OUT").expect("ACAFLY_PREP_OUT"));
        std::fs::create_dir_all(&root).unwrap();
        let entries: Vec<Prep> = serde_json::from_str(&std::fs::read_to_string(&spec).unwrap()).unwrap();
        let mut faits = std::collections::HashSet::new();
        for e in std::fs::read_dir(&root).unwrap().flatten() {
            if let Some(it) = std::fs::read_to_string(e.path().join("meta.json")).ok().and_then(|s| serde_json::from_str::<LibItem>(&s).ok()) {
                faits.insert(it.name); // reprise après coupure
            }
        }
        for e in entries {
            if faits.contains(&e.name) {
                continue;
            }
            let src = PathBuf::from(&e.src);
            let mut it: LibItem = serde_json::from_str(&std::fs::read_to_string(src.join("meta.json")).unwrap()).unwrap();
            it.dir = src.clone();
            let (mut patch, _) = Patch::load(&it.preset()).unwrap();
            let mut g = e.gain_db;
            let mut id = 9100;
            while g.abs() > 0.05 {
                let step = g.clamp(-36.0, 24.0);
                let kind = crate::params::FxType::Utility;
                let mut slot = crate::dsp::patch::FxSlot::new(kind, id);
                for (k, v) in [("gain", step), ("dc", 0.0)] {
                    let j = kind.params().iter().position(|d| d.id == k).unwrap();
                    slot.p[j] = v;
                }
                patch.fx.push(slot);
                g -= step;
                id += 1;
            }
            let opt = SaveOptions {
                name: e.name.clone(),
                category: e.category.clone(),
                kind: it.kind,
                note: it.note,
                vel: 1.0,
                hold_ms: 150.0,
                normalize: it.kind == LibKind::OneShot,
                bpm: 124.0,
            };
            let mut item = save_to(&root, &patch, &opt).unwrap();
            item.tags = e.tags;
            item.essential = e.essential;
            write_meta(&item).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2)); // ids distincts
        }
    }

    #[test]
    #[ignore]
    fn importer_pack() {
        let spec = std::env::var("ACAFLY_PACK").expect("ACAFLY_PACK");
        let base = Path::new(&spec).parent().unwrap().to_path_buf();
        let entries: Vec<Entry> = serde_json::from_str(&std::fs::read_to_string(&spec).unwrap()).unwrap();
        // tout valider avant d'écrire quoi que ce soit dans la bibliothèque
        for e in &entries {
            for k in e.preset.p.keys() {
                assert!(crate::params::PARAMS.iter().any(|d| &d.id == k), "{} : paramètre inconnu {k}", e.name);
            }
            for f in &e.preset.fx {
                for k in f.p.keys() {
                    assert!(f.kind.params().iter().any(|d| &d.id == k), "{} : paramètre d'effet inconnu {k}", e.name);
                }
            }
            for m in &e.preset.mods {
                assert!(crate::params::PARAMS.iter().any(|d| d.id == m.dst), "{} : destination inconnue {}", e.name, m.dst);
            }
            let (_, warn) = Patch::from_file(&e.preset, Some(&base));
            assert!(warn.is_empty(), "{} : {warn:?}", e.name);
        }
        if std::env::var("ACAFLY_DRY").is_ok() {
            return;
        }
        for e in entries {
            let (patch, _) = Patch::from_file(&e.preset, Some(&base));
            let opt = SaveOptions {
                name: e.name.clone(),
                category: e.category.clone(),
                kind: e.kind,
                note: e.note,
                vel: 1.0,
                hold_ms: e.hold_ms.unwrap_or(400.0),
                normalize: e.wav.is_none(),
                bpm: e.bpm.unwrap_or(166.0),
            };
            let item = save(&patch, &opt).unwrap_or_else(|err| panic!("{} : {err}", e.name));
            if let Some(w) = &e.wav {
                std::fs::copy(base.join(w), item.wav()).unwrap();
            }
            println!("OK {}", item.dir.display());
            std::thread::sleep(std::time::Duration::from_millis(3)); // ids distincts
        }
    }
}
