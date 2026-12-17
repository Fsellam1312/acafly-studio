//! Patch Forge : valeurs des paramètres, tables, samples, matrice, rack d'effets.
//! Format disque JSON versionné ; les champs absents prennent leur défaut.

use super::wavetable::{self, Wavetable};
use crate::params::{self, FxType, ModSrc, NUM_LFO, PARAMS};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

pub struct SampleData {
    pub name: String,
    pub data: Vec<f32>,
    pub sr: f32,
    /// niveaux ½, ¼, … (lecture sinc sans repli quand on transpose vers le haut)
    pub mips: Vec<Vec<f32>>,
}

impl SampleData {
    pub fn new(name: String, data: Vec<f32>, sr: f32) -> SampleData {
        // la boucle de l'oscillateur Sample s'arrête au plus à longueur − 1
        let mips = super::resample::build_mips(&data, data.len());
        SampleData { name, data, sr, mips }
    }
    /// Niveau 0 = original.
    #[inline]
    pub fn level(&self, l: usize) -> &[f32] {
        if l == 0 { &self.data } else { &self.mips[l - 1] }
    }
    pub fn levels(&self) -> usize {
        1 + self.mips.len()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModDst {
    Param(usize),
    Fx { slot: u32, param: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModRow {
    pub src: ModSrc,
    pub dst: ModDst,
    pub amt: f32,
    pub bipolar: bool,
    pub aux: Option<ModSrc>,
    pub curve: f32,
    pub bypass: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FxSlot {
    pub id: u32,
    pub kind: FxType,
    pub on: bool,
    pub p: Vec<f32>,
}

impl FxSlot {
    pub fn new(kind: FxType, id: u32) -> Self {
        FxSlot { id, kind, on: true, p: kind.params().iter().map(|d| d.def).collect() }
    }
}

/// Origine d'une table, pour la sauvegarde.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TableRef {
    Builtin(String),
    File(String),
}

#[derive(Clone)]
pub struct Patch {
    pub name: String,
    pub category: String,
    pub p: Vec<f32>,
    pub tables: [Arc<Wavetable>; 3],
    pub table_refs: [TableRef; 3],
    pub samples: [Option<Arc<SampleData>>; 3],
    pub sample_refs: [Option<String>; 3],
    pub mods: Vec<ModRow>,
    pub fx: Vec<FxSlot>,
    pub lfo_draw: [Vec<f32>; NUM_LFO],
}

static BUILTIN_CACHE: LazyLock<Mutex<HashMap<String, Arc<Wavetable>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn builtin_table(name: &str) -> Arc<Wavetable> {
    let mut c = BUILTIN_CACHE.lock().unwrap();
    c.entry(name.to_string()).or_insert_with(|| wavetable::builtin(name)).clone()
}

static FILE_CACHE: LazyLock<Mutex<HashMap<PathBuf, Arc<Wavetable>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn file_table(path: &Path) -> Result<Arc<Wavetable>, String> {
    if let Some(t) = FILE_CACHE.lock().unwrap().get(path) {
        return Ok(t.clone());
    }
    let t = wavetable::load_wavetable(path)?;
    FILE_CACHE.lock().unwrap().insert(path.to_path_buf(), t.clone());
    Ok(t)
}

pub fn load_sample(path: &Path) -> Result<Arc<SampleData>, String> {
    let (data, sr) = wavetable::read_wav_mono(path)?;
    Ok(Arc::new(SampleData::new(path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), data, sr as f32)))
}

impl Default for Patch {
    fn default() -> Self {
        let t = builtin_table("Basic Shapes");
        Patch {
            name: "Init".into(),
            category: "Autre".into(),
            p: PARAMS.iter().map(|d| d.def).collect(),
            tables: [t.clone(), t.clone(), t],
            table_refs: std::array::from_fn(|_| TableRef::Builtin("Basic Shapes".into())),
            samples: [None, None, None],
            sample_refs: [None, None, None],
            mods: Vec::new(),
            fx: Vec::new(),
            lfo_draw: std::array::from_fn(|_| vec![0.0, 1.0, 0.5, 0.25, 0.75, 0.0, 1.0, 0.5, 0.2, 0.8, 0.4, 0.6, 0.1, 0.9, 0.3, 0.7]),
        }
    }
}

impl PartialEq for Patch {
    fn eq(&self, o: &Self) -> bool {
        self.p == o.p
            && self.name == o.name
            && self.category == o.category
            && self.table_refs == o.table_refs
            && self.sample_refs == o.sample_refs
            && self.mods == o.mods
            && self.fx == o.fx
            && self.lfo_draw == o.lfo_draw
            && (0..3).all(|i| Arc::ptr_eq(&self.tables[i], &o.tables[i]))
    }
}

impl Patch {
    pub fn get(&self, id: &str) -> f32 {
        self.p[params::pid(id)]
    }
    pub fn set(&mut self, id: &str, v: f32) {
        let i = params::pid(id);
        self.p[i] = PARAMS[i].clamp(v);
    }
    pub fn next_fx_id(&self) -> u32 {
        self.fx.iter().map(|f| f.id).max().unwrap_or(0) + 1
    }
    /// Structure du rack (ids/types) : si elle change, le moteur reconstruit ses effets.
    pub fn fx_signature(&self) -> Vec<(u32, FxType)> {
        self.fx.iter().map(|f| (f.id, f.kind)).collect()
    }

    // ---------- Sérialisation ----------
    pub fn to_file(&self) -> PatchFile {
        PatchFile {
            format: "acafly-forge".into(),
            version: 1,
            name: self.name.clone(),
            category: self.category.clone(),
            p: PARAMS.iter().zip(&self.p).filter(|(d, v)| (**v - d.def).abs() > 1e-9).map(|(d, v)| (d.id.clone(), *v)).collect(),
            tables: self.table_refs.to_vec(),
            samples: self.sample_refs.to_vec(),
            mods: self
                .mods
                .iter()
                .map(|m| ModRowFile {
                    src: m.src,
                    dst: match &m.dst {
                        ModDst::Param(i) => PARAMS[*i].id.clone(),
                        ModDst::Fx { slot, param } => {
                            let kind = self.fx.iter().find(|f| f.id == *slot).map(|f| f.kind);
                            let pid = kind.map(|k| k.params()[*param].id.clone()).unwrap_or_default();
                            format!("fx:{slot}:{pid}")
                        }
                    },
                    amt: m.amt,
                    bipolar: m.bipolar,
                    aux: m.aux,
                    curve: m.curve,
                    bypass: m.bypass,
                })
                .collect(),
            fx: self
                .fx
                .iter()
                .map(|f| FxSlotFile { id: f.id, kind: f.kind, on: f.on, p: f.kind.params().iter().zip(&f.p).map(|(d, v)| (d.id.clone(), *v)).collect(), key: None })
                .collect(),
            lfo_draw: self.lfo_draw.to_vec(),
        }
    }

    /// `base` : dossier du preset, pour résoudre les fichiers relatifs (tables/samples copiés).
    pub fn from_file(f: &PatchFile, base: Option<&Path>) -> (Patch, Vec<String>) {
        let mut warn = Vec::new();
        let mut patch = Patch { name: f.name.clone(), category: f.category.clone(), ..Patch::default() };
        for (id, v) in &f.p {
            if let Some(i) = params::try_pid(id) {
                patch.p[i] = PARAMS[i].clamp(*v);
            }
        }
        let resolve = |s: &str| -> PathBuf {
            let p = PathBuf::from(s);
            if p.is_absolute() { p } else { base.map(|b| b.join(&p)).unwrap_or(p) }
        };
        for i in 0..3 {
            if let Some(r) = f.tables.get(i) {
                match r {
                    TableRef::Builtin(n) => {
                        patch.tables[i] = builtin_table(n);
                        patch.table_refs[i] = r.clone();
                    }
                    TableRef::File(s) => match file_table(&resolve(s)) {
                        Ok(t) => {
                            patch.tables[i] = t;
                            patch.table_refs[i] = TableRef::File(resolve(s).to_string_lossy().to_string());
                        }
                        Err(e) => warn.push(format!("Table osc {} introuvable ({e})", params::OSC_NAMES[i])),
                    },
                }
            }
            if let Some(Some(s)) = f.samples.get(i) {
                match load_sample(&resolve(s)) {
                    Ok(d) => {
                        patch.samples[i] = Some(d);
                        patch.sample_refs[i] = Some(resolve(s).to_string_lossy().to_string());
                    }
                    Err(e) => warn.push(format!("Sample osc {} introuvable ({e})", params::OSC_NAMES[i])),
                }
            }
        }
        for fs in &f.fx {
            let mut slot = FxSlot::new(fs.kind, fs.id);
            slot.on = fs.on;
            for (k, v) in &fs.p {
                if let Some(j) = fs.kind.params().iter().position(|d| &d.id == k) {
                    slot.p[j] = fs.kind.params()[j].clamp(*v);
                }
            }
            patch.fx.push(slot);
        }
        for m in &f.mods {
            let dst = if let Some(rest) = m.dst.strip_prefix("fx:") {
                let mut it = rest.splitn(2, ':');
                let slot: u32 = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
                let pname = it.next().unwrap_or("");
                match patch.fx.iter().find(|f| f.id == slot).and_then(|f| f.kind.params().iter().position(|d| d.id == pname)) {
                    Some(param) => ModDst::Fx { slot, param },
                    None => continue,
                }
            } else {
                match params::try_pid(&m.dst) {
                    Some(i) => ModDst::Param(i),
                    None => continue,
                }
            };
            patch.mods.push(ModRow { src: m.src, dst, amt: m.amt, bipolar: m.bipolar, aux: m.aux, curve: m.curve, bypass: m.bypass });
        }
        for (i, d) in f.lfo_draw.iter().enumerate().take(NUM_LFO) {
            if !d.is_empty() {
                patch.lfo_draw[i] = d.clone();
            }
        }
        (patch, warn)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(&self.to_file()).map_err(|e| e.to_string())?;
        crate::util::write_atomic(path, json.as_bytes())
    }
    pub fn load(path: &Path) -> Result<(Patch, Vec<String>), String> {
        let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let f: PatchFile = serde_json::from_str(&s).map_err(|e| format!("preset invalide : {e}"))?;
        Ok(Patch::from_file(&f, path.parent()))
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PatchFile {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub category: String,
    pub p: BTreeMap<String, f32>,
    pub tables: Vec<TableRef>,
    pub samples: Vec<Option<String>>,
    pub mods: Vec<ModRowFile>,
    pub fx: Vec<FxSlotFile>,
    pub lfo_draw: Vec<Vec<f32>>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ModRowFile {
    pub src: ModSrc,
    pub dst: String,
    pub amt: f32,
    #[serde(default)]
    pub bipolar: bool,
    #[serde(default)]
    pub aux: Option<ModSrc>,
    #[serde(default)]
    pub curve: f32,
    #[serde(default)]
    pub bypass: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FxSlotFile {
    pub id: u32,
    pub kind: FxType,
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default)]
    pub p: BTreeMap<String, f32>,
    /// source de la clé (sidechain) : id de la piste écoutée (Grid seulement)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<u32>,
}
fn yes() -> bool {
    true
}

// ---------- Presets d'usine ----------

fn row(src: ModSrc, dst: &str, amt: f32) -> ModRow {
    ModRow { src, dst: ModDst::Param(params::pid(dst)), amt, bipolar: false, aux: None, curve: 0.0, bypass: false }
}

pub fn factory_presets() -> Vec<Patch> {
    let mut v = Vec::new();

    // Kick : sinus + enveloppe de pitch + clic de bruit
    let mut k = Patch { name: "Kick Forge".into(), category: "Kick".into(), ..Patch::default() };
    k.table_refs[0] = TableRef::Builtin("Sine".into());
    k.tables[0] = builtin_table("Sine");
    k.set("A.level", 0.9);
    k.set("A.oct", 0.0);
    k.set("A.rand", 0.0);
    k.set("A.route", 3.0);
    k.set("env1.attack", 0.0);
    k.set("env1.decay", 0.45);
    k.set("env1.sustain", 0.0);
    k.set("env1.release", 0.08);
    k.set("env2.attack", 0.0);
    k.set("env2.decay", 0.09);
    k.set("env2.dcurve", -0.9);
    k.set("env2.sustain", 0.0);
    k.set("noise.on", 1.0);
    k.set("noise.level", 0.25);
    k.set("env3.attack", 0.0);
    k.set("env3.decay", 0.012);
    k.set("env3.sustain", 0.0);
    k.set("filt1.type", 2.0);
    k.set("filt1.cutoff", 3000.0);
    k.set("voice.poly", 1.0);
    k.mods.push(row(ModSrc::Env(1), "A.coarse", 0.5));
    k.mods.push(row(ModSrc::Env(2), "noise.level", 0.5));
    k.set("noise.level", 0.0);
    let mut d = FxSlot::new(FxType::Distortion, 1);
    d.p[1] = 0.2;
    k.fx.push(d);
    v.push(k);

    // Basse reese
    let mut b = Patch { name: "Reese Forge".into(), category: "Bass".into(), ..Patch::default() };
    b.set("A.wtpos", 0.67);
    b.set("A.uni", 4.0);
    b.set("A.detune", 0.18);
    b.set("A.oct", -1.0);
    b.set("filt1.type", 9.0);
    b.set("filt1.cutoff", 900.0);
    b.set("filt1.res", 0.3);
    b.set("filt1.drive", 0.3);
    b.set("sub.on", 1.0);
    b.set("sub.level", 0.6);
    b.set("voice.mono", 1.0);
    b.set("voice.legato", 1.0);
    b.set("voice.porta", 0.06);
    b.mods.push(row(ModSrc::Lfo(0), "filt1.cutoff", 0.15));
    b.set("lfo1.sync", 11.0);
    b.fx.push(FxSlot::new(FxType::Distortion, 1));
    v.push(b);

    // Supersaw
    let mut s = Patch { name: "Supersaw Forge".into(), category: "Lead".into(), ..Patch::default() };
    s.set("A.wtpos", 0.67);
    s.set("A.uni", 7.0);
    s.set("A.detune", 0.3);
    s.set("B.on", 1.0);
    s.set("B.wtpos", 0.67);
    s.set("B.uni", 5.0);
    s.set("B.oct", 1.0);
    s.set("B.level", 0.4);
    s.set("filt1.type", 0.0);
    s.set("filt1.cutoff", 6000.0);
    s.set("env1.release", 0.3);
    let mut r = FxSlot::new(FxType::Reverb, 1);
    r.p[8] = 0.2;
    s.fx.push(FxSlot::new(FxType::Chorus, 2));
    s.fx.push(r);
    v.push(s);

    // Pad
    let mut pd = Patch { name: "Pad Formant".into(), category: "Pad".into(), ..Patch::default() };
    pd.table_refs[0] = TableRef::Builtin("Formant".into());
    pd.tables[0] = builtin_table("Formant");
    pd.set("A.uni", 3.0);
    pd.set("env1.attack", 0.8);
    pd.set("env1.release", 1.5);
    pd.set("lfo1.rate", 0.2);
    pd.set("lfo1.sync", 0.0);
    pd.mods.push(row(ModSrc::Lfo(0), "A.wtpos", 0.8));
    let mut rv = FxSlot::new(FxType::Reverb, 1);
    rv.p[8] = 0.45;
    pd.fx.push(rv);
    v.push(pd);

    // Pluck
    let mut pl = Patch { name: "Pluck".into(), category: "Pluck".into(), ..Patch::default() };
    pl.set("A.wtpos", 0.67);
    pl.set("A.uni", 3.0);
    pl.set("env1.decay", 0.4);
    pl.set("env1.sustain", 0.0);
    pl.set("env1.release", 0.25);
    pl.set("filt1.type", 1.0);
    pl.set("filt1.cutoff", 300.0);
    pl.set("filt1.res", 0.25);
    pl.set("env2.decay", 0.25);
    pl.mods.push(row(ModSrc::Env(1), "filt1.cutoff", 0.55));
    let mut dl = FxSlot::new(FxType::Delay, 1);
    dl.p[8] = 0.2;
    pl.fx.push(dl);
    v.push(pl);

    // Hat
    let mut h = Patch { name: "Hat Forge".into(), category: "Hat".into(), ..Patch::default() };
    h.set("A.on", 0.0);
    h.set("noise.on", 1.0);
    h.set("noise.level", 0.8);
    h.set("filt1.type", 3.0);
    h.set("filt1.cutoff", 7000.0);
    h.set("env1.attack", 0.0);
    h.set("env1.decay", 0.06);
    h.set("env1.sustain", 0.0);
    h.set("env1.release", 0.05);
    v.push(h);

    // Snare
    let mut sn = Patch { name: "Snare Forge".into(), category: "Snare".into(), ..Patch::default() };
    sn.table_refs[0] = TableRef::Builtin("Sine".into());
    sn.tables[0] = builtin_table("Sine");
    sn.set("A.oct", -1.0);
    sn.set("A.semi", 7.0);
    sn.set("A.rand", 0.0);
    sn.set("A.level", 0.6);
    sn.set("A.route", 3.0);
    sn.set("noise.on", 1.0);
    sn.set("noise.level", 0.7);
    sn.set("filt1.type", 4.0);
    sn.set("filt1.cutoff", 2500.0);
    sn.set("filt1.res", 0.2);
    sn.set("env1.attack", 0.0);
    sn.set("env1.decay", 0.18);
    sn.set("env1.sustain", 0.0);
    sn.set("env1.release", 0.1);
    sn.set("env2.attack", 0.0);
    sn.set("env2.decay", 0.04);
    sn.mods.push(row(ModSrc::Env(1), "A.coarse", 0.12));
    v.push(sn);

    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aller_retour_json() {
        for p in factory_presets() {
            let f = p.to_file();
            let s = serde_json::to_string(&f).unwrap();
            let f2: PatchFile = serde_json::from_str(&s).unwrap();
            let (p2, w) = Patch::from_file(&f2, None);
            assert!(w.is_empty());
            assert_eq!(p.p, p2.p);
            assert_eq!(p.mods, p2.mods);
            assert_eq!(p.fx, p2.fx);
        }
    }
}
