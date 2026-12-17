//! Table de tous les paramètres de Forge (bornes, courbe, défaut).
//! La modulation travaille en valeurs normalisées 0..1 puis repasse par `norm_to_value`.

use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Curve {
    Lin,
    Log,
    Pow3,
    Int,
    Enum,
}

#[derive(Clone, Debug)]
pub struct ParamDef {
    pub id: String,
    pub label: &'static str,
    pub min: f32,
    pub max: f32,
    pub def: f32,
    pub curve: Curve,
    pub options: &'static [&'static str],
    pub unit: &'static str,
}

impl ParamDef {
    /// Choix discret (entier, liste) : jamais lissé.
    pub fn is_discrete(&self) -> bool {
        matches!(self.curve, Curve::Int | Curve::Enum)
    }

    pub fn norm_to_value(&self, n: f32) -> f32 {
        let n = n.clamp(0.0, 1.0);
        match self.curve {
            Curve::Log => self.min * (self.max / self.min).powf(n),
            Curve::Pow3 => self.min + (self.max - self.min) * n * n * n,
            Curve::Int | Curve::Enum => (self.min + (self.max - self.min) * n).round(),
            Curve::Lin => self.min + (self.max - self.min) * n,
        }
    }
    pub fn value_to_norm(&self, v: f32) -> f32 {
        if self.max == self.min {
            return 0.0;
        }
        let n = match self.curve {
            Curve::Log => (v / self.min).ln() / (self.max / self.min).ln(),
            Curve::Pow3 => ((v - self.min) / (self.max - self.min)).max(0.0).cbrt(),
            _ => (v - self.min) / (self.max - self.min),
        };
        if n.is_finite() { n.clamp(0.0, 1.0) } else { 0.0 }
    }
    pub fn clamp(&self, v: f32) -> f32 {
        let v = v.clamp(self.min.min(self.max), self.max.max(self.min));
        match self.curve {
            Curve::Int | Curve::Enum => v.round(),
            _ => v,
        }
    }
    pub fn format(&self, v: f32) -> String {
        if self.curve == Curve::Enum {
            return self.options.get(v as usize).copied().unwrap_or("?").to_string();
        }
        if self.curve == Curve::Int {
            return format!("{}", v as i32);
        }
        match self.unit {
            "Hz" => if v >= 1000.0 { format!("{:.2} kHz", v / 1000.0) } else if v < 10.0 { format!("{:.2} Hz", v) } else { format!("{:.0} Hz", v) },
            "s" => if v < 1.0 { format!("{:.0} ms", v * 1000.0) } else { format!("{:.2} s", v) },
            "ms" => format!("{:.1} ms", v),
            "dB" => format!("{:+.1} dB", v),
            "ct" => format!("{:+.0} ct", v),
            "st" => format!("{:+.2} st", v),
            _ => if (self.max - self.min).abs() <= 2.0 { format!("{:.0} %", self.value_to_norm(v) * 100.0) } else { format!("{:.2}", v) },
        }
    }
}

pub const WARPS: &[&str] = &[
    "Aucun", "Sync", "Bend +", "Bend −", "Bend ±", "PWM", "Asym +", "Asym −", "Flip", "Miroir",
    "Quantize", "Remap sinus", "Phase dist.", "FM par B", "FM par C", "FM par A", "FM par Sub", "FM par bruit",
    "PM par B", "AM par B", "RM par B", "RM par C",
];
pub const FILTER_TYPES: &[&str] = &[
    "LP 12", "LP 24", "HP 12", "HP 24", "BP 12", "BP 24", "Notch", "Peak", "Allpass",
    "Ladder LP 24", "Ladder LP 12", "Diode LP", "Comb +", "Comb −", "Formant", "Phaser 4", "Bitcrush LP",
];
pub const ROUTES: &[&str] = &["Filtre 1", "Filtre 2", "F1 + F2", "Direct"];
pub const OSC_TYPES: &[&str] = &["Wavetable", "Sample"];
pub const SUB_SHAPES: &[&str] = &["Sinus", "Triangle", "Scie", "Carré", "Pulse 25%"];
pub const NOISE_TYPES: &[&str] = &["Blanc", "Rose", "Brun", "Crackle", "Digital S&H", "Bleu"];
pub const LFO_SHAPES: &[&str] = &["Sinus", "Triangle", "Scie montante", "Scie descendante", "Carré", "S&H", "Aléatoire lissé", "Chaos Lorenz", "Chaos Rössler", "Dessin"];
pub const LFO_MODES: &[&str] = &["Trig", "Free", "Env"];
pub const ONOFF: &[&str] = &["Off", "On"];
pub const LOOP_MODES: &[&str] = &["Off", "Avant", "Ping-pong"];
pub const FILTER_ROUTING: &[&str] = &["Série", "Parallèle"];
pub const PORTA_MODES: &[&str] = &["Toujours", "Legato"];

/// Divisions de synchro tempo : (libellé, durée en noires). 0 = Hz libre.
pub const SYNC_DIVS: &[(&str, f32)] = &[
    ("Hz", 0.0), ("8 mes", 32.0), ("4 mes", 16.0), ("2 mes", 8.0), ("1 mes", 4.0), ("1/2", 2.0), ("1/2 T", 4.0 / 3.0),
    ("1/4 .", 1.5), ("1/4", 1.0), ("1/4 T", 2.0 / 3.0), ("1/8 .", 0.75), ("1/8", 0.5), ("1/8 T", 1.0 / 3.0),
    ("1/16 .", 0.375), ("1/16", 0.25), ("1/16 T", 1.0 / 6.0), ("1/32", 0.125), ("1/64", 0.0625),
];
pub static SYNC_LABELS: LazyLock<Vec<&'static str>> = LazyLock::new(|| SYNC_DIVS.iter().map(|d| d.0).collect());

pub const NUM_LFO: usize = 8;
pub const NUM_ENV: usize = 4;
pub const NUM_MACRO: usize = 8;
pub const OSC_NAMES: [&str; 3] = ["A", "B", "C"];
pub const LFO_MAX_HZ: f32 = 200.0;

fn p(v: &mut Vec<ParamDef>, id: String, label: &'static str, min: f32, max: f32, def: f32, curve: Curve, unit: &'static str) {
    v.push(ParamDef { id, label, min, max, def, curve, options: &[], unit });
}
fn e(v: &mut Vec<ParamDef>, id: String, label: &'static str, options: &'static [&'static str], def: f32) {
    v.push(ParamDef { id, label, min: 0.0, max: (options.len() - 1) as f32, def, curve: Curve::Enum, options, unit: "" });
}

fn build() -> Vec<ParamDef> {
    use Curve::*;
    let mut v = Vec::new();
    for (i, o) in OSC_NAMES.iter().enumerate() {
        e(&mut v, format!("{o}.on"), "On", ONOFF, if i == 0 { 1.0 } else { 0.0 });
        e(&mut v, format!("{o}.type"), "Type", OSC_TYPES, 0.0);
        p(&mut v, format!("{o}.level"), "Niveau", 0.0, 1.0, 0.75, Lin, "");
        p(&mut v, format!("{o}.pan"), "Pan", -1.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{o}.oct"), "Oct", -4.0, 4.0, 0.0, Int, "");
        p(&mut v, format!("{o}.semi"), "Semi", -12.0, 12.0, 0.0, Int, "");
        p(&mut v, format!("{o}.fine"), "Fine", -100.0, 100.0, 0.0, Lin, "ct");
        p(&mut v, format!("{o}.coarse"), "Pitch", -48.0, 48.0, 0.0, Lin, "st");
        p(&mut v, format!("{o}.wtpos"), "WT Pos", 0.0, 1.0, 0.0, Lin, "");
        e(&mut v, format!("{o}.smooth"), "Smooth", ONOFF, 1.0);
        e(&mut v, format!("{o}.warp1"), "Warp 1", WARPS, 0.0);
        p(&mut v, format!("{o}.warp1amt"), "Warp 1", 0.0, 1.0, 0.0, Lin, "");
        e(&mut v, format!("{o}.warp2"), "Warp 2", WARPS, 0.0);
        p(&mut v, format!("{o}.warp2amt"), "Warp 2", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{o}.uni"), "Unison", 1.0, 16.0, 1.0, Int, "");
        p(&mut v, format!("{o}.detune"), "Detune", 0.0, 1.0, 0.25, Lin, "");
        p(&mut v, format!("{o}.blend"), "Blend", 0.0, 1.0, 0.75, Lin, "");
        p(&mut v, format!("{o}.width"), "Largeur", 0.0, 1.0, 1.0, Lin, "");
        p(&mut v, format!("{o}.phase"), "Phase", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{o}.rand"), "Random", 0.0, 1.0, 1.0, Lin, "");
        e(&mut v, format!("{o}.route"), "Sortie", ROUTES, 0.0);
        e(&mut v, format!("{o}.kt"), "Keytrack", ONOFF, 1.0);
        p(&mut v, format!("{o}.sstart"), "Début", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{o}.send"), "Fin", 0.0, 1.0, 1.0, Lin, "");
        e(&mut v, format!("{o}.sloop"), "Boucle", LOOP_MODES, 0.0);
        p(&mut v, format!("{o}.sls"), "Boucle début", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{o}.sle"), "Boucle fin", 0.0, 1.0, 1.0, Lin, "");
        p(&mut v, format!("{o}.sxf"), "Crossfade", 0.0, 0.5, 0.01, Lin, "");
        p(&mut v, format!("{o}.sroot"), "Note racine", 0.0, 127.0, 60.0, Int, "");
        e(&mut v, format!("{o}.srev"), "Reverse", ONOFF, 0.0);
    }
    e(&mut v, "sub.on".into(), "On", ONOFF, 0.0);
    e(&mut v, "sub.shape".into(), "Forme", SUB_SHAPES, 0.0);
    p(&mut v, "sub.oct".into(), "Oct", -4.0, 0.0, -1.0, Int, "");
    p(&mut v, "sub.level".into(), "Niveau", 0.0, 1.0, 0.75, Lin, "");
    p(&mut v, "sub.pan".into(), "Pan", -1.0, 1.0, 0.0, Lin, "");
    e(&mut v, "sub.route".into(), "Sortie", ROUTES, 3.0);

    e(&mut v, "noise.on".into(), "On", ONOFF, 0.0);
    e(&mut v, "noise.type".into(), "Type", NOISE_TYPES, 0.0);
    p(&mut v, "noise.level".into(), "Niveau", 0.0, 1.0, 0.5, Lin, "");
    p(&mut v, "noise.pan".into(), "Pan", -1.0, 1.0, 0.0, Lin, "");
    p(&mut v, "noise.pitch".into(), "Pitch", 0.0, 1.0, 1.0, Lin, "");
    p(&mut v, "noise.width".into(), "Stéréo", 0.0, 1.0, 1.0, Lin, "");
    e(&mut v, "noise.route".into(), "Sortie", ROUTES, 0.0);

    for (i, f) in ["filt1", "filt2"].iter().enumerate() {
        e(&mut v, format!("{f}.on"), "On", ONOFF, if i == 0 { 1.0 } else { 0.0 });
        e(&mut v, format!("{f}.type"), "Type", FILTER_TYPES, if i == 0 { 1.0 } else { 2.0 });
        p(&mut v, format!("{f}.cutoff"), "Cutoff", 20.0, 20000.0, if i == 0 { 20000.0 } else { 20.0 }, Log, "Hz");
        p(&mut v, format!("{f}.res"), "Réso", 0.0, 1.0, 0.1, Lin, "");
        p(&mut v, format!("{f}.drive"), "Drive", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{f}.mix"), "Mix", 0.0, 1.0, 1.0, Lin, "");
        p(&mut v, format!("{f}.kt"), "Keytrack", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{f}.pan"), "Pan", -1.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("{f}.level"), "Niveau", 0.0, 1.0, 1.0, Lin, "");
    }
    e(&mut v, "filt.routing".into(), "Routage", FILTER_ROUTING, 1.0);

    for i in 1..=NUM_ENV {
        p(&mut v, format!("env{i}.delay"), "Delay", 0.0, 4.0, 0.0, Pow3, "s");
        p(&mut v, format!("env{i}.attack"), "Attack", 0.0, 16.0, 0.001, Pow3, "s");
        p(&mut v, format!("env{i}.hold"), "Hold", 0.0, 8.0, 0.0, Pow3, "s");
        p(&mut v, format!("env{i}.decay"), "Decay", 0.0, 16.0, if i == 1 { 1.0 } else { 0.4 }, Pow3, "s");
        p(&mut v, format!("env{i}.sustain"), "Sustain", 0.0, 1.0, if i == 1 { 1.0 } else { 0.0 }, Lin, "");
        p(&mut v, format!("env{i}.release"), "Release", 0.0, 16.0, if i == 1 { 0.05 } else { 0.2 }, Pow3, "s");
        p(&mut v, format!("env{i}.acurve"), "Courbe A", -1.0, 1.0, 0.3, Lin, "");
        p(&mut v, format!("env{i}.dcurve"), "Courbe D", -1.0, 1.0, -0.5, Lin, "");
        p(&mut v, format!("env{i}.rcurve"), "Courbe R", -1.0, 1.0, -0.5, Lin, "");
        e(&mut v, format!("env{i}.legatoRetrig"), "Retrig legato", ONOFF, 0.0);
    }
    for i in 1..=NUM_LFO {
        p(&mut v, format!("lfo{i}.rate"), "Vitesse", 0.01, LFO_MAX_HZ, 2.0, Log, "Hz");
        // index 8 = 1/4
        v.push(ParamDef { id: format!("lfo{i}.sync"), label: "Sync", min: 0.0, max: (SYNC_DIVS.len() - 1) as f32, def: 8.0, curve: Enum, options: sync_labels_static(), unit: "" });
        e(&mut v, format!("lfo{i}.shape"), "Forme", LFO_SHAPES, 0.0);
        e(&mut v, format!("lfo{i}.mode"), "Mode", LFO_MODES, 0.0);
        p(&mut v, format!("lfo{i}.phase"), "Phase", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("lfo{i}.smooth"), "Lissage", 0.0, 1.0, 0.0, Lin, "");
        p(&mut v, format!("lfo{i}.rise"), "Rise", 0.0, 8.0, 0.0, Pow3, "s");
        p(&mut v, format!("lfo{i}.delay"), "Delay", 0.0, 8.0, 0.0, Pow3, "s");
    }
    for i in 1..=NUM_MACRO {
        p(&mut v, format!("macro{i}"), "Macro", 0.0, 1.0, 0.0, Lin, "");
    }
    p(&mut v, "voice.poly".into(), "Polyphonie", 1.0, 32.0, 8.0, Int, "");
    e(&mut v, "voice.mono".into(), "Mono", ONOFF, 0.0);
    e(&mut v, "voice.legato".into(), "Legato", ONOFF, 0.0);
    p(&mut v, "voice.porta".into(), "Portamento", 0.0, 4.0, 0.0, Pow3, "s");
    e(&mut v, "voice.portaMode".into(), "Glide", PORTA_MODES, 0.0);
    p(&mut v, "voice.pbRange".into(), "Pitch bend", 0.0, 24.0, 2.0, Int, "");
    p(&mut v, "voice.velAmp".into(), "Vélocité", 0.0, 1.0, 0.75, Lin, "");
    p(&mut v, "master.vol".into(), "Volume", 0.0, 1.0, 0.7, Lin, "");
    p(&mut v, "global.tune".into(), "Accord", -100.0, 100.0, 0.0, Lin, "ct");
    e(&mut v, "voice.antiClick".into(), "Anti-clic", ONOFF, 0.0);
    v
}

fn sync_labels_static() -> &'static [&'static str] {
    // Liste figée pour les menus déroulants
    const L: &[&str] = &[
        "Hz", "8 mes", "4 mes", "2 mes", "1 mes", "1/2", "1/2 T", "1/4 .", "1/4", "1/4 T", "1/8 .", "1/8", "1/8 T",
        "1/16 .", "1/16", "1/16 T", "1/32", "1/64",
    ];
    L
}

pub static PARAMS: LazyLock<Vec<ParamDef>> = LazyLock::new(build);
pub static PARAM_INDEX: LazyLock<HashMap<String, usize>> =
    LazyLock::new(|| PARAMS.iter().enumerate().map(|(i, p)| (p.id.clone(), i)).collect());

pub fn pid(id: &str) -> usize {
    *PARAM_INDEX.get(id).unwrap_or_else(|| panic!("paramètre inconnu : {id}"))
}
pub fn try_pid(id: &str) -> Option<usize> {
    PARAM_INDEX.get(id).copied()
}
pub fn num_params() -> usize {
    PARAMS.len()
}

/// Indices pré-calculés, utilisés dans les boucles DSP.
#[derive(Clone, Copy)]
pub struct OscIx {
    pub on: usize, pub type_: usize, pub level: usize, pub pan: usize, pub oct: usize, pub semi: usize, pub fine: usize,
    pub coarse: usize, pub wtpos: usize, pub smooth: usize, pub warp1: usize, pub warp1amt: usize, pub warp2: usize,
    pub warp2amt: usize, pub uni: usize, pub detune: usize, pub blend: usize, pub width: usize, pub phase: usize,
    pub rand: usize, pub route: usize, pub kt: usize, pub sstart: usize, pub send: usize, pub sloop: usize, pub sls: usize,
    pub sle: usize, pub sxf: usize, pub sroot: usize, pub srev: usize,
}
#[derive(Clone, Copy)]
pub struct FiltIx { pub on: usize, pub type_: usize, pub cutoff: usize, pub res: usize, pub drive: usize, pub mix: usize, pub kt: usize, pub pan: usize, pub level: usize }
#[derive(Clone, Copy)]
pub struct EnvIx { pub delay: usize, pub attack: usize, pub hold: usize, pub decay: usize, pub sustain: usize, pub release: usize, pub acurve: usize, pub dcurve: usize, pub rcurve: usize, pub legato_retrig: usize }
#[derive(Clone, Copy)]
pub struct LfoIx { pub rate: usize, pub sync: usize, pub shape: usize, pub mode: usize, pub phase: usize, pub smooth: usize, pub rise: usize, pub delay: usize }

pub struct Ix {
    pub osc: [OscIx; 3],
    pub filt: [FiltIx; 2],
    pub env: [EnvIx; NUM_ENV],
    pub lfo: [LfoIx; NUM_LFO],
    pub macros: [usize; NUM_MACRO],
    pub sub_on: usize, pub sub_shape: usize, pub sub_oct: usize, pub sub_level: usize, pub sub_pan: usize, pub sub_route: usize,
    pub noise_on: usize, pub noise_type: usize, pub noise_level: usize, pub noise_pan: usize, pub noise_pitch: usize, pub noise_width: usize, pub noise_route: usize,
    pub filt_routing: usize,
    pub poly: usize, pub mono: usize, pub legato: usize, pub porta: usize, pub porta_mode: usize, pub pb_range: usize, pub vel_amp: usize, pub anti_click: usize,
    pub master_vol: usize, pub tune: usize,
}

pub static IX: LazyLock<Ix> = LazyLock::new(|| {
    let osc = |o: &str| OscIx {
        on: pid(&format!("{o}.on")), type_: pid(&format!("{o}.type")), level: pid(&format!("{o}.level")), pan: pid(&format!("{o}.pan")),
        oct: pid(&format!("{o}.oct")), semi: pid(&format!("{o}.semi")), fine: pid(&format!("{o}.fine")), coarse: pid(&format!("{o}.coarse")),
        wtpos: pid(&format!("{o}.wtpos")), smooth: pid(&format!("{o}.smooth")), warp1: pid(&format!("{o}.warp1")), warp1amt: pid(&format!("{o}.warp1amt")),
        warp2: pid(&format!("{o}.warp2")), warp2amt: pid(&format!("{o}.warp2amt")), uni: pid(&format!("{o}.uni")), detune: pid(&format!("{o}.detune")),
        blend: pid(&format!("{o}.blend")), width: pid(&format!("{o}.width")), phase: pid(&format!("{o}.phase")), rand: pid(&format!("{o}.rand")),
        route: pid(&format!("{o}.route")), kt: pid(&format!("{o}.kt")), sstart: pid(&format!("{o}.sstart")), send: pid(&format!("{o}.send")),
        sloop: pid(&format!("{o}.sloop")), sls: pid(&format!("{o}.sls")), sle: pid(&format!("{o}.sle")), sxf: pid(&format!("{o}.sxf")),
        sroot: pid(&format!("{o}.sroot")), srev: pid(&format!("{o}.srev")),
    };
    let filt = |f: &str| FiltIx {
        on: pid(&format!("{f}.on")), type_: pid(&format!("{f}.type")), cutoff: pid(&format!("{f}.cutoff")), res: pid(&format!("{f}.res")),
        drive: pid(&format!("{f}.drive")), mix: pid(&format!("{f}.mix")), kt: pid(&format!("{f}.kt")), pan: pid(&format!("{f}.pan")), level: pid(&format!("{f}.level")),
    };
    let env = |i: usize| EnvIx {
        delay: pid(&format!("env{i}.delay")), attack: pid(&format!("env{i}.attack")), hold: pid(&format!("env{i}.hold")), decay: pid(&format!("env{i}.decay")),
        sustain: pid(&format!("env{i}.sustain")), release: pid(&format!("env{i}.release")), acurve: pid(&format!("env{i}.acurve")),
        dcurve: pid(&format!("env{i}.dcurve")), rcurve: pid(&format!("env{i}.rcurve")), legato_retrig: pid(&format!("env{i}.legatoRetrig")),
    };
    let lfo = |i: usize| LfoIx {
        rate: pid(&format!("lfo{i}.rate")), sync: pid(&format!("lfo{i}.sync")), shape: pid(&format!("lfo{i}.shape")), mode: pid(&format!("lfo{i}.mode")),
        phase: pid(&format!("lfo{i}.phase")), smooth: pid(&format!("lfo{i}.smooth")), rise: pid(&format!("lfo{i}.rise")), delay: pid(&format!("lfo{i}.delay")),
    };
    Ix {
        osc: [osc("A"), osc("B"), osc("C")],
        filt: [filt("filt1"), filt("filt2")],
        env: std::array::from_fn(|i| env(i + 1)),
        lfo: std::array::from_fn(|i| lfo(i + 1)),
        macros: std::array::from_fn(|i| pid(&format!("macro{}", i + 1))),
        sub_on: pid("sub.on"), sub_shape: pid("sub.shape"), sub_oct: pid("sub.oct"), sub_level: pid("sub.level"), sub_pan: pid("sub.pan"), sub_route: pid("sub.route"),
        noise_on: pid("noise.on"), noise_type: pid("noise.type"), noise_level: pid("noise.level"), noise_pan: pid("noise.pan"),
        noise_pitch: pid("noise.pitch"), noise_width: pid("noise.width"), noise_route: pid("noise.route"),
        filt_routing: pid("filt.routing"),
        poly: pid("voice.poly"), mono: pid("voice.mono"), legato: pid("voice.legato"), porta: pid("voice.porta"), porta_mode: pid("voice.portaMode"),
        pb_range: pid("voice.pbRange"), vel_amp: pid("voice.velAmp"), anti_click: pid("voice.antiClick"), master_vol: pid("master.vol"), tune: pid("global.tune"),
    }
});

// ---------- Sources de modulation ----------
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ModSrc {
    Env(u8),
    Lfo(u8),
    Vel,
    Note,
    Rand,
    ModWheel,
    PitchBend,
    Aftertouch,
    Macro(u8),
}
impl ModSrc {
    pub fn all() -> Vec<ModSrc> {
        let mut v = Vec::new();
        for i in 0..NUM_ENV as u8 { v.push(ModSrc::Env(i)); }
        for i in 0..NUM_LFO as u8 { v.push(ModSrc::Lfo(i)); }
        v.extend([ModSrc::Vel, ModSrc::Note, ModSrc::Rand, ModSrc::ModWheel, ModSrc::PitchBend, ModSrc::Aftertouch]);
        for i in 0..NUM_MACRO as u8 { v.push(ModSrc::Macro(i)); }
        v
    }
    pub fn label(&self) -> String {
        match self {
            ModSrc::Env(i) => format!("ENV {}", i + 1),
            ModSrc::Lfo(i) => format!("LFO {}", i + 1),
            ModSrc::Vel => "Vélocité".into(),
            ModSrc::Note => "Note".into(),
            ModSrc::Rand => "Aléa note".into(),
            ModSrc::ModWheel => "Mod wheel".into(),
            ModSrc::PitchBend => "Pitch bend".into(),
            ModSrc::Aftertouch => "Aftertouch".into(),
            ModSrc::Macro(i) => format!("Macro {}", i + 1),
        }
    }
    /// Sources globales : seules autorisées sur les paramètres d'effets.
    pub fn is_global(&self) -> bool {
        matches!(self, ModSrc::ModWheel | ModSrc::PitchBend | ModSrc::Aftertouch | ModSrc::Macro(_))
    }
    /// Index dans le tableau de sources d'une voix.
    pub fn slot(&self) -> usize {
        match *self {
            ModSrc::Env(i) => i as usize,
            ModSrc::Lfo(i) => NUM_ENV + i as usize,
            ModSrc::Vel => NUM_ENV + NUM_LFO,
            ModSrc::Note => NUM_ENV + NUM_LFO + 1,
            ModSrc::Rand => NUM_ENV + NUM_LFO + 2,
            ModSrc::ModWheel => NUM_ENV + NUM_LFO + 3,
            ModSrc::PitchBend => NUM_ENV + NUM_LFO + 4,
            ModSrc::Aftertouch => NUM_ENV + NUM_LFO + 5,
            ModSrc::Macro(i) => NUM_ENV + NUM_LFO + 6 + i as usize,
        }
    }
}
pub const NUM_SRC_SLOTS: usize = NUM_ENV + NUM_LFO + 6 + NUM_MACRO;

// ---------- Effets ----------
pub const DIST_MODES: &[&str] = &["Tube", "Soft clip", "Hard clip", "Diode 1", "Diode 2", "Fold linéaire", "Fold sinus", "Zero-Square", "Downsample", "Asym", "Rectify", "Overdrive", "Bitcrush"];
pub const REVERB_TYPES: &[&str] = &["Hall", "Plate", "Room", "Vintage", "Nitrous", "Basin"];
pub const DELAY_MODES: &[&str] = &["Normal", "Ping-pong", "Tap = délai"];
pub const DIST_FMODES: &[&str] = &["Off", "Pré", "Post"];
pub const DIST_FTYPES: &[&str] = &["LP", "BP", "HP"];
pub const EQ_LOW: &[&str] = &["Shelf", "Peak", "HP"];
pub const EQ_HIGH: &[&str] = &["Shelf", "Peak", "LP"];
pub const MB_MODES: &[&str] = &["Off", "On (3 bandes)"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FxType {
    Hyper, Distortion, Flanger, Phaser, Chorus, Delay, Comp, Reverb, Eq, Filter, Bode, Utility,
    // effets simples de piste (les anciens inserts fixes de Grid)
    TrackDist, TrackCrush, TrackHp, TrackLp, TrackEq, TrackChorus, TrackComp,
    // compresseur à clé externe (sidechain)
    TrackScComp,
}
/// Effets de Forge.
pub const FX_ALL: [FxType; 12] = [
    FxType::Hyper, FxType::Distortion, FxType::Flanger, FxType::Phaser, FxType::Chorus, FxType::Delay,
    FxType::Comp, FxType::Reverb, FxType::Eq, FxType::Filter, FxType::Bode, FxType::Utility,
];
/// Effets simples de piste (Grid).
pub const TRACK_FX_SIMPLE: [FxType; 8] = [
    FxType::TrackDist, FxType::TrackCrush, FxType::TrackHp, FxType::TrackLp, FxType::TrackEq, FxType::TrackChorus, FxType::TrackComp,
    FxType::TrackScComp,
];
pub const TRACK_DIST_TYPES: &[&str] = &["Douce", "Tube", "Dure", "Fold"];

fn fx(id: &str, label: &'static str, min: f32, max: f32, def: f32, curve: Curve, unit: &'static str) -> ParamDef {
    ParamDef { id: id.into(), label, min, max, def, curve, options: &[], unit }
}
fn fxe(id: &str, label: &'static str, options: &'static [&'static str], def: f32) -> ParamDef {
    ParamDef { id: id.into(), label, min: 0.0, max: (options.len() - 1) as f32, def, curve: Curve::Enum, options, unit: "" }
}

impl FxType {
    pub fn label(&self) -> &'static str {
        match self {
            FxType::Hyper => "Hyper / Dimension", FxType::Distortion => "Distortion", FxType::Flanger => "Flanger",
            FxType::Phaser => "Phaser", FxType::Chorus => "Chorus", FxType::Delay => "Delay", FxType::Comp => "Compresseur",
            FxType::Reverb => "Reverb", FxType::Eq => "Égaliseur", FxType::Filter => "Filtre", FxType::Bode => "Bode (freq shift)",
            FxType::Utility => "Utility",
            FxType::TrackDist => "Saturation", FxType::TrackCrush => "Bitcrush", FxType::TrackHp => "Passe-haut",
            FxType::TrackLp => "Passe-bas", FxType::TrackEq => "EQ 3 bandes", FxType::TrackChorus => "Chorus simple",
            FxType::TrackComp => "Comp 1 bouton", FxType::TrackScComp => "Comp sidechain",
        }
    }
    /// Effet simple de piste : réglages appliqués tels quels (sans lissage, comme les anciens inserts).
    pub fn is_track_simple(&self) -> bool {
        TRACK_FX_SIMPLE.contains(self)
    }
    pub fn params(&self) -> &'static [ParamDef] {
        &FX_PARAMS[*self as usize]
    }
    pub fn param_index(&self, id: &str) -> usize {
        self.params().iter().position(|p| p.id == id).unwrap_or_else(|| panic!("param fx inconnu : {id}"))
    }
}

pub static FX_PARAMS: LazyLock<Vec<Vec<ParamDef>>> = LazyLock::new(|| {
    use Curve::*;
    let sync = sync_labels_static();
    vec![
        // Hyper
        vec![fx("rate", "Vitesse", 0.0, 1.0, 0.4, Lin, ""), fx("detune", "Detune", 0.0, 1.0, 0.25, Lin, ""), fx("unison", "Unison", 1.0, 7.0, 4.0, Int, ""),
             fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, ""), fx("dimSize", "Dim taille", 0.0, 1.0, 0.5, Lin, ""), fx("dimMix", "Dim mix", 0.0, 1.0, 0.0, Lin, "")],
        // Distortion
        vec![fxe("mode", "Mode", DIST_MODES, 0.0), fx("drive", "Drive", 0.0, 1.0, 0.25, Lin, ""), fx("bias", "DC bias", -1.0, 1.0, 0.0, Lin, ""),
             fxe("fmode", "Filtre", DIST_FMODES, 0.0), fxe("ftype", "Type", DIST_FTYPES, 0.0), fx("ffreq", "Fréq", 20.0, 20000.0, 2000.0, Log, "Hz"),
             fx("fq", "Q", 0.0, 1.0, 0.2, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 1.0, Lin, ""), fx("out", "Sortie", -24.0, 12.0, 0.0, Lin, "dB")],
        // Flanger
        vec![fx("rate", "Vitesse", 0.01, 20.0, 0.3, Log, "Hz"), fx("depth", "Profondeur", 0.0, 1.0, 0.5, Lin, ""), fx("feedback", "Feedback", -0.98, 0.98, 0.5, Lin, ""),
             fx("phase", "Phase stéréo", 0.0, 1.0, 0.25, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, "")],
        // Phaser
        vec![fx("rate", "Vitesse", 0.01, 20.0, 0.4, Log, "Hz"), fx("depth", "Profondeur", 0.0, 1.0, 0.6, Lin, ""), fx("freq", "Fréq", 40.0, 10000.0, 600.0, Log, "Hz"),
             fx("feedback", "Feedback", -0.95, 0.95, 0.5, Lin, ""), fx("stages", "Étages", 2.0, 12.0, 4.0, Int, ""), fx("phase", "Phase stéréo", 0.0, 1.0, 0.25, Lin, ""),
             fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, "")],
        // Chorus
        vec![fx("rate", "Vitesse", 0.01, 10.0, 0.8, Log, "Hz"), fx("delay", "Délai", 1.0, 40.0, 12.0, Lin, "ms"), fx("depth", "Profondeur", 0.0, 1.0, 0.4, Lin, ""),
             fx("feedback", "Feedback", 0.0, 0.95, 0.1, Lin, ""), fx("lpf", "LPF", 200.0, 20000.0, 8000.0, Log, "Hz"), fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, "")],
        // Delay
        vec![fxe("mode", "Mode", DELAY_MODES, 0.0),
             ParamDef { id: "sync".into(), label: "Sync", min: 0.0, max: (sync.len() - 1) as f32, def: 11.0, curve: Enum, options: sync, unit: "" },
             fx("timeL", "Temps G", 1.0, 2000.0, 250.0, Log, "ms"), fx("timeR", "Temps D", 1.0, 2000.0, 375.0, Log, "ms"),
             fx("offset", "Décalage D", 0.0, 1.0, 0.5, Lin, ""), fx("feedback", "Feedback", 0.0, 1.0, 0.4, Lin, ""),
             fx("hpf", "HPF", 20.0, 5000.0, 100.0, Log, "Hz"), fx("lpf", "LPF", 500.0, 20000.0, 9000.0, Log, "Hz"), fx("mix", "Mix", 0.0, 1.0, 0.25, Lin, "")],
        // Comp
        vec![fx("threshold", "Seuil", -60.0, 0.0, -18.0, Lin, "dB"), fx("ratio", "Ratio", 1.0, 20.0, 4.0, Log, ""), fx("attack", "Attaque", 0.1, 200.0, 5.0, Log, "ms"),
             fx("release", "Release", 5.0, 2000.0, 120.0, Log, "ms"), fx("knee", "Knee", 0.0, 24.0, 6.0, Lin, "dB"), fx("gain", "Gain", -12.0, 24.0, 0.0, Lin, "dB"),
             fxe("multiband", "Multibande", MB_MODES, 0.0), fx("mix", "Mix", 0.0, 1.0, 1.0, Lin, "")],
        // Reverb
        vec![fxe("type", "Type", REVERB_TYPES, 0.0), fx("size", "Taille", 0.0, 1.0, 0.6, Lin, ""), fx("decay", "Decay", 0.1, 30.0, 2.5, Log, "s"),
             fx("predelay", "Pré-délai", 0.0, 250.0, 10.0, Lin, "ms"), fx("damp", "Damping", 0.0, 1.0, 0.4, Lin, ""), fx("lowcut", "Low cut", 20.0, 2000.0, 150.0, Log, "Hz"),
             fx("width", "Largeur", 0.0, 1.0, 1.0, Lin, ""), fx("mod", "Modulation", 0.0, 1.0, 0.2, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 0.25, Lin, "")],
        // Eq
        vec![fxe("ltype", "Bas", EQ_LOW, 0.0), fx("lfreq", "Fréq bas", 20.0, 2000.0, 120.0, Log, "Hz"), fx("lq", "Q bas", 0.1, 10.0, 0.7, Log, ""),
             fx("lgain", "Gain bas", -24.0, 24.0, 0.0, Lin, "dB"), fxe("htype", "Haut", EQ_HIGH, 0.0), fx("hfreq", "Fréq haut", 500.0, 20000.0, 6000.0, Log, "Hz"),
             fx("hq", "Q haut", 0.1, 10.0, 0.7, Log, ""), fx("hgain", "Gain haut", -24.0, 24.0, 0.0, Lin, "dB")],
        // Filter
        vec![fxe("type", "Type", FILTER_TYPES, 0.0), fx("cutoff", "Cutoff", 20.0, 20000.0, 2000.0, Log, "Hz"), fx("res", "Réso", 0.0, 1.0, 0.2, Lin, ""),
             fx("drive", "Drive", 0.0, 1.0, 0.0, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 1.0, Lin, "")],
        // Bode
        vec![fx("shift", "Décalage", -1.0, 1.0, 0.1, Lin, ""), fx("spread", "Spread", 0.0, 1.0, 0.0, Lin, ""), fx("feedback", "Feedback", 0.0, 0.95, 0.0, Lin, ""),
             fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, "")],
        // Utility
        vec![fx("gain", "Gain", -36.0, 24.0, 0.0, Lin, "dB"), fx("pan", "Pan", -1.0, 1.0, 0.0, Lin, ""), fx("width", "Largeur", 0.0, 2.0, 1.0, Lin, ""),
             fxe("monobass", "Basses mono", ONOFF, 0.0), fx("monofreq", "Fréq mono", 40.0, 500.0, 120.0, Log, "Hz"),
             fxe("invL", "Inverser G", ONOFF, 0.0), fxe("invR", "Inverser D", ONOFF, 0.0), fxe("dc", "Filtre DC", ONOFF, 1.0)],
        // TrackDist
        vec![fxe("type", "Type", TRACK_DIST_TYPES, 0.0), fx("drive", "Drive", 0.0, 1.0, 0.35, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 1.0, Lin, "")],
        // TrackCrush
        vec![fx("bits", "Bits", 2.0, 16.0, 8.0, Int, ""), fx("rate", "Réduction", 0.0, 1.0, 0.3, Lin, "")],
        // TrackHp
        vec![fx("freq", "Fréq", 20.0, 8000.0, 200.0, Log, "Hz"), fx("res", "Réso", 0.0, 1.0, 0.2, Lin, "")],
        // TrackLp
        vec![fx("freq", "Fréq", 60.0, 20000.0, 3000.0, Log, "Hz"), fx("res", "Réso", 0.0, 1.0, 0.2, Lin, "")],
        // TrackEq
        vec![fx("low", "Graves", -12.0, 12.0, 0.0, Lin, "dB"), fx("mid", "Médiums", -12.0, 12.0, 0.0, Lin, "dB"), fx("high", "Aigus", -12.0, 12.0, 0.0, Lin, "dB")],
        // TrackChorus
        vec![fx("rate", "Vitesse", 0.05, 5.0, 0.6, Log, "Hz"), fx("depth", "Profondeur", 0.0, 1.0, 0.5, Lin, ""), fx("mix", "Mix", 0.0, 1.0, 0.5, Lin, "")],
        // TrackComp
        vec![fx("amount", "Quantité", 0.0, 1.0, 0.5, Lin, "")],
        // TrackScComp
        vec![fx("threshold", "Seuil", -60.0, 0.0, -24.0, Lin, "dB"), fx("ratio", "Ratio", 1.0, 20.0, 6.0, Log, ""), fx("attack", "Attaque", 0.1, 50.0, 1.0, Log, "ms"),
             fx("release", "Release", 10.0, 1000.0, 150.0, Log, "ms"), fx("keyhp", "Filtre clé", 20.0, 1000.0, 20.0, Log, "Hz"), fx("makeup", "Gain", 0.0, 24.0, 0.0, Lin, "dB"),
             fx("mix", "Mix", 0.0, 1.0, 1.0, Lin, "")],
    ]
});

/// Hz du décalage Bode à partir de la valeur −1..1 (courbe cubique, ±4 kHz).
pub fn bode_hz(v: f32) -> f32 {
    v * v * v * 4000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_coherente() {
        assert!(num_params() > 200);
        for p in PARAMS.iter() {
            assert!(p.def >= p.min.min(p.max) && p.def <= p.max.max(p.min), "{}", p.id);
            let n = p.value_to_norm(p.def);
            let back = p.norm_to_value(n);
            assert!((back - p.def).abs() <= (p.max - p.min).abs() * 1e-3 + 1e-4, "{} {} {}", p.id, p.def, back);
        }
        for fxt in FX_ALL {
            assert!(!fxt.params().is_empty());
        }
        let _ = &*IX;
    }
}
