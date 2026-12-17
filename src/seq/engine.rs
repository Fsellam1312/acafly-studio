//! Moteur de lecture Grid : séquence les patterns des scènes, joue les synthés Forge et
//! les kits, mixe (volume, pan, filtre, sends, sidechain, automation), retours A/B, master.
//!
//! Rendu par blocs internes fixes de `SUB` échantillons → identique en temps réel et à l'export.

use crate::dsp::master::Limiter;
use super::model::*;
use crate::dsp::filter::Filter;
use crate::dsp::fx::{FxCtx, FxRack};
use crate::dsp::patch::{FxSlot, Patch};
use crate::dsp::synth::{PreparedPatch, Synth};
use super::sampler::SamplerState;
use crate::params::FxType;
use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

pub const SUB: usize = 64;
const KIT_VOICES: usize = 24;
const MAX_EV: usize = 64;

pub struct StereoSample {
    pub name: String,
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub sr: f32,
    /// niveaux ½, ¼, … de chaque canal (lecture sinc du sampler)
    pub mips_l: Vec<Vec<f32>>,
    pub mips_r: Vec<Vec<f32>>,
}
impl StereoSample {
    pub fn new(name: String, l: Vec<f32>, r: Vec<f32>, sr: f32) -> StereoSample {
        // fin de boucle maximale du sampler : longueur − 3
        let mips_l = crate::dsp::resample::build_mips(&l, l.len().saturating_sub(3));
        let mips_r = crate::dsp::resample::build_mips(&r, r.len().saturating_sub(3));
        StereoSample { name, l, r, sr, mips_l, mips_r }
    }
    /// Canaux (G, D) du niveau `lv` (0 = original).
    #[inline]
    pub fn level(&self, lv: usize) -> (&[f32], &[f32]) {
        if lv == 0 { (&self.l, &self.r) } else { (&self.mips_l[lv - 1], &self.mips_r[lv - 1]) }
    }
    pub fn levels(&self) -> usize {
        1 + self.mips_l.len().min(self.mips_r.len())
    }
    pub fn load(path: &std::path::Path) -> Result<StereoSample, String> {
        let (ch, sr) = crate::dsp::wavetable::read_wav(path)?;
        let l = ch.first().cloned().unwrap_or_default();
        let r = ch.get(1).cloned().unwrap_or_else(|| l.clone());
        Ok(StereoSample::new(path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), l, r, sr as f32))
    }
    pub fn len(&self) -> usize {
        self.l.len()
    }
}

// ---------- instantané de lecture (construit côté interface) ----------

#[derive(Clone, Default)]
pub struct PadRt {
    pub sample: Option<Arc<StereoSample>>,
    pub level: f32,
    pub pan: f32,
    pub tune: f32,
    pub decay: f32,
    pub reverse: bool,
    pub choke: u8,
}

pub struct TrackRt {
    pub id: u32,
    pub kit: bool,
    pub pads: Vec<PadRt>,
    pub patterns: Vec<Pattern>,
    pub autos: Vec<AutoClip>,
    /// piste sample mélodique : réglages et son chargé
    pub sampler: Option<(SamplerSettings, Option<Arc<StereoSample>>)>,
    pub vol: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub filter: f32,
    pub send_a: f32,
    pub send_b: f32,
    pub sc_source: Option<usize>,
    pub sc_amount: f32,
    pub sc_release: f32,
    /// chaîne d'effets (valeurs de base)
    pub inserts: Vec<FxSlot>,
    /// bus de groupe (pas de notes : reçoit ses pistes)
    pub bus: bool,
    /// bus de sortie (index de piste), sinon le master
    pub parent: Option<usize>,
    /// audible compte tenu des mute/solo des bus (solo d'un bus = ses pistes ; solo d'une piste = ses bus)
    pub audible: bool,
    /// clés sidechain : (rang de l'effet dans la chaîne, piste source)
    pub keys: Vec<(usize, usize)>,
}

pub struct SceneRt {
    pub patterns: Vec<Option<usize>>,
    /// clip d'automation par piste
    pub autos: Vec<Option<usize>>,
    pub len: i64,
    pub repeats: u32,
    pub hold: bool,
    /// décalage de départ dans les patterns et clips (ticks)
    pub start: i64,
}

pub struct Song {
    pub bpm: f32,
    pub swing: f32,
    pub swing8: bool,
    pub tracks: Vec<TrackRt>,
    /// ordre de rendu : pistes avant leur bus, source d'une clé avant la piste qui l'écoute
    pub order: Vec<usize>,
    pub scenes: Vec<SceneRt>,
    pub ret_a: Vec<FxSlot>,
    pub ret_b: Vec<FxSlot>,
    pub ret_a_gain: f32,
    pub ret_b_gain: f32,
    pub master_gain: f32,
    pub limit_on: bool,
    pub limit_ceil_db: f32,
    pub metronome: bool,
}

pub fn db_to_gain(db: f32) -> f32 {
    if db <= -59.9 { 0.0 } else { 10f32.powf(db / 20.0) }
}

pub fn fx_slots(v: &[FxSlotFileWrap]) -> Vec<FxSlot> {
    v.iter()
        .map(|w| {
            let f = &w.0;
            let mut s = FxSlot::new(f.kind, f.id);
            s.on = f.on;
            for (k, val) in &f.p {
                if let Some(j) = f.kind.params().iter().position(|d| &d.id == k) {
                    s.p[j] = f.kind.params()[j].clamp(*val);
                }
            }
            s
        })
        .collect()
}

impl Song {
    /// `load` charge (avec cache) un sample par chemin.
    pub fn build(p: &Project, load: &mut dyn FnMut(&str) -> Option<Arc<StereoSample>>) -> Song {
        let tracks: Vec<TrackRt> = p
            .tracks
            .iter()
            .map(|t| {
                let pads = match &t.kind {
                    TrackKind::Kit { pads } => pads
                        .iter()
                        .map(|pd| PadRt {
                            sample: pd.sample.as_deref().and_then(|s| load(s)),
                            level: pd.level,
                            pan: pd.pan,
                            tune: pd.tune,
                            decay: pd.decay,
                            reverse: pd.reverse,
                            choke: pd.choke,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let sampler = match &t.kind {
                    TrackKind::Sampler(s) => Some((s.clone(), s.sample.as_deref().and_then(|p| load(p)))),
                    _ => None,
                };
                TrackRt {
                    id: t.id,
                    kit: t.is_kit(),
                    pads,
                    patterns: t.patterns.clone(),
                    autos: t.autos.clone(),
                    sampler,
                    vol: db_to_gain(t.vol_db),
                    pan: t.pan,
                    mute: t.mute,
                    solo: t.solo,
                    filter: t.filter,
                    send_a: t.send_a,
                    send_b: t.send_b,
                    sc_source: t.sc_source.and_then(|id| p.track_index(id)).filter(|&i| p.tracks[i].id != t.id),
                    sc_amount: t.sc_amount,
                    sc_release: t.sc_release,
                    inserts: fx_slots(&t.inserts),
                    bus: t.is_bus(),
                    parent: None,
                    audible: true,
                    keys: Vec::new(),
                }
            })
            .collect();
        let mut tracks = tracks;
        let order = route(p, &mut tracks);
        let scenes = p
            .scenes
            .iter()
            .map(|s| SceneRt {
                patterns: p.tracks.iter().map(|t| s.pattern_for(t.id).filter(|&i| i < t.patterns.len())).collect(),
                autos: p.tracks.iter().map(|t| s.auto_for(t.id).filter(|&i| i < t.autos.len())).collect(),
                len: s.len_bars(&p.tracks) as i64 * BAR,
                repeats: s.repeats.max(1),
                hold: s.hold,
                start: s.start_ticks(),
            })
            .collect();
        Song {
            bpm: p.bpm.clamp(20.0, 300.0),
            swing: p.swing.clamp(0.0, 1.0),
            swing8: p.swing8,
            tracks,
            order,
            scenes,
            ret_a: fx_slots(&p.return_a),
            ret_b: fx_slots(&p.return_b),
            ret_a_gain: db_to_gain(p.ret_a_db),
            ret_b_gain: db_to_gain(p.ret_b_db),
            master_gain: db_to_gain(p.master_db),
            limit_on: p.master_limit,
            limit_ceil_db: p.master_ceiling_db.clamp(-12.0, 0.0),
            metronome: p.metronome,
        }
    }

    /// Longueur totale du morceau (toutes les scènes, répétitions comprises), en ticks.
    pub fn song_len(&self) -> i64 {
        self.scenes.iter().map(|s| s.len * s.repeats as i64).sum()
    }
}

/// Routage : bus de sortie (boucles coupées), audibilité (mute/solo propagés), clés sidechain,
/// et ordre de rendu (tri topologique stable : sans bus ni clé, c'est 0, 1, 2…).
fn route(p: &Project, tracks: &mut [TrackRt]) -> Vec<usize> {
    let n = tracks.len().min(MAX_TRACKS);
    let mut parent: Vec<Option<usize>> = (0..n).map(|i| p.parent_of(i).filter(|&j| j < n)).collect();
    // une boucle de bus (fichier modifié à la main) : on coupe la sortie de celui qui la ferme
    for i in 0..n {
        let mut j = parent[i];
        let mut steps = 0;
        while let Some(x) = j {
            if x == i || steps > n {
                parent[i] = None;
                break;
            }
            j = parent[x];
            steps += 1;
        }
    }
    let ancestors = |i: usize| {
        let mut v = Vec::new();
        let mut j = parent[i];
        while let Some(x) = j {
            v.push(x);
            j = parent[x];
        }
        v
    };
    let any_solo = p.tracks.iter().take(n).any(|t| t.solo);
    for i in 0..n {
        let up = ancestors(i);
        let muted = p.tracks[i].mute || up.iter().any(|&a| p.tracks[a].mute);
        let soloed = p.tracks[i].solo
            || up.iter().any(|&a| p.tracks[a].solo)
            || (0..n).any(|d| p.tracks[d].solo && ancestors(d).contains(&i));
        tracks[i].audible = !muted && (!any_solo || soloed);
        tracks[i].parent = parent[i];
        tracks[i].keys = p.tracks[i]
            .inserts
            .iter()
            .enumerate()
            .filter(|(_, w)| w.0.kind == FxType::TrackScComp)
            .filter_map(|(j, w)| w.0.key.and_then(|id| p.track_index(id)).filter(|&s| s != i && s < n).map(|s| (j, s)))
            .collect();
    }
    // prédécesseurs : les pistes du bus, les sources de clé
    let preds: Vec<Vec<usize>> = (0..n)
        .map(|i| {
            let mut v: Vec<usize> = (0..n).filter(|&c| parent[c] == Some(i)).collect();
            v.extend(tracks[i].keys.iter().map(|k| k.1));
            v
        })
        .collect();
    let mut done = vec![false; n];
    let mut order = Vec::with_capacity(n);
    while order.len() < n {
        // la plus petite piste prête ; sinon (boucle de clés) la plus petite restante :
        // sa clé viendra alors du bloc précédent
        let pick = (0..n).find(|&i| !done[i] && preds[i].iter().all(|&q| done[q])).or_else(|| (0..n).find(|&i| !done[i])).unwrap();
        done[pick] = true;
        order.push(pick);
    }
    order
}

/// Décalage de swing d'une position (en ticks).
#[inline]
pub fn swing_offset(start: i64, swing: f32, swing8: bool) -> i64 {
    if swing <= 0.0 {
        return 0;
    }
    let unit = if swing8 { PPQ / 2 } else { PPQ / 4 };
    let pos = start.rem_euclid(unit * 2);
    if pos >= unit && pos < unit * 2 {
        // jusqu'à un feel triolet : l'off-beat glisse de unit/3
        (swing * unit as f32 / 3.0).round() as i64
    } else {
        0
    }
}

// ---------- commandes ----------

pub enum Cmd {
    SetSong(Arc<Song>),
    AttachSynth(u32, Box<Synth>),
    SetTrackPatch(u32, Box<PreparedPatch>),
    Play { scene: usize, song_mode: bool },
    Stop,
    QueueScene(usize),
    SetSongMode(bool),
    /// boucle d'édition : (scène, début, fin) en ticks de la scène
    SetLoop(Option<(usize, i64, i64)>),
    TrackNote { id: u32, key: u8, vel: f32, on: bool },
    SetRecord(Option<u32>),
    // Forge (aperçu hors transport)
    ForgePatch(Box<PreparedPatch>),
    ForgeSynth(Box<Synth>),
    ForgeNote { key: u8, vel: f32, on: bool },
    ForgeAllOff,
    ForgeCtl { mw: f32, pb: f32, at: f32 },
    PreviewSample(Option<Arc<StereoSample>>),
    SetMasterRack(FxRack),
    /// chaîne d'effets d'une piste (construite côté interface)
    SetTrackRack(u32, FxRack),
    /// profil de qualité en direct : Économe (sinon Maximale)
    SetLiveEco(bool),
    Panic,
}

/// Note enregistrée en live, renvoyée à l'interface.
#[derive(Clone, Copy, Debug)]
pub struct RecNote {
    pub track: u32,
    pub pattern: usize,
    pub start: i64,
    pub len: i64,
    pub key: u8,
    pub vel: f32,
}

/// État partagé lisible par l'interface.
pub struct Shared {
    pub playing: AtomicBool,
    pub scene: AtomicUsize,
    pub queued: AtomicUsize, // usize::MAX = aucune
    pub scene_tick: AtomicI64,
    pub rep: AtomicU32,
    pub song_tick: AtomicI64,
    pub peaks: Vec<AtomicU32>, // MAX_TRACKS pistes + master G/D
    pub cpu: AtomicU32,
    pub forge_peak: AtomicU32,
}
impl Shared {
    pub fn new() -> Arc<Shared> {
        Arc::new(Shared {
            playing: AtomicBool::new(false),
            scene: AtomicUsize::new(0),
            queued: AtomicUsize::new(usize::MAX),
            scene_tick: AtomicI64::new(0),
            rep: AtomicU32::new(0),
            song_tick: AtomicI64::new(0),
            peaks: (0..MAX_TRACKS + 2).map(|_| AtomicU32::new(0)).collect(),
            cpu: AtomicU32::new(0),
            forge_peak: AtomicU32::new(0),
        })
    }
    pub fn take_peak(&self, i: usize) -> f32 {
        f32::from_bits(self.peaks[i].swap(0, Ordering::Relaxed))
    }
}
fn bump_peak(a: &AtomicU32, v: f32) {
    let cur = f32::from_bits(a.load(Ordering::Relaxed));
    if v > cur {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

// ---------- état par piste ----------

#[derive(Clone, Copy)]
struct KitVoice {
    active: bool,
    pad: usize,
    pos: f64,
    rate: f64,
    gain_l: f32,
    gain_r: f32,
    decay_k: f32,
    env: f32,
    fade: f32, // > 0 : fondu de choke en cours (pas par échantillon)
    reverse: bool,
    choke: u8,
}
impl Default for KitVoice {
    fn default() -> Self {
        KitVoice { active: false, pad: 0, pos: 0.0, rate: 1.0, gain_l: 1.0, gain_r: 1.0, decay_k: 0.0, env: 1.0, fade: 0.0, reverse: false, choke: 0 }
    }
}

#[derive(Clone, Copy)]
struct Ev {
    off: usize,
    key: u8,
    vel: f32,
    on: bool,
    len: i64,
}

struct TrackState {
    id: Option<u32>,
    synth: Option<Box<Synth>>,
    kit: [KitVoice; KIT_VOICES],
    smp: SamplerState,
    offs: Vec<(u64, u8)>, // fins de notes en attente (échantillon absolu, note)
    evs: [Ev; MAX_EV],
    nev: usize,
    trig: [usize; 16],
    ntrig: usize,
    filt: [Filter; 2],
    /// réglage du filtre one-knob, lissé (automation par paliers de 64 échantillons)
    filt_s: f32,
    /// chaîne d'effets de la piste (même structure que `TrackRt::inserts`, sinon contournée)
    rack: FxRack,
    g_l: f32,
    g_r: f32,
    g_a: f32,
    g_b: f32,
    /// gains pas encore lissés depuis la remise à zéro (un bus part directement de sa valeur)
    snap: bool,
    duck_t: f32,
    live: Vec<(u8, f32, i64, usize)>, // notes live tenues : (note, vél, tick début, pattern)
    bl: [f32; SUB],
    br: [f32; SUB],
}
impl TrackState {
    fn new(sr: f32) -> TrackState {
        TrackState {
            id: None,
            synth: None,
            kit: [KitVoice::default(); KIT_VOICES],
            smp: SamplerState::default(),
            offs: Vec::with_capacity(256),
            evs: [Ev { off: 0, key: 0, vel: 0.0, on: false, len: 0 }; MAX_EV],
            nev: 0,
            trig: [0; 16],
            ntrig: 0,
            filt: [Filter::new(sr), Filter::new(sr)],
            filt_s: 0.0,
            rack: FxRack { slots: Vec::new() },
            g_l: 0.0,
            g_r: 0.0,
            g_a: 0.0,
            g_b: 0.0,
            snap: true,
            duck_t: 1e9,
            live: Vec::with_capacity(32),
            bl: [0.0; SUB],
            br: [0.0; SUB],
        }
    }
    fn push_ev(&mut self, e: Ev) {
        if self.nev < MAX_EV {
            self.evs[self.nev] = e;
            self.nev += 1;
        }
    }
}

pub struct Engine {
    sr: f32,
    pub song: Arc<Song>,
    slots: Vec<TrackState>,
    map: [usize; MAX_TRACKS], // index piste → slot
    ret_a: FxRack,
    ret_b: FxRack,
    master: FxRack,
    limiter: Limiter,
    lim_on: bool,
    playing: bool,
    song_mode: bool,
    scene: usize,
    rep: u32,
    tick: f64,
    song_tick: f64,
    queued: Option<usize>,
    loop_range: Option<(usize, i64, i64)>,
    abs: u64,
    record: Option<u32>,
    forge: Option<Box<Synth>>,
    preview: Option<(Arc<StereoSample>, f64)>,
    click_t: f32,
    click_hi: bool,
    pub export_mode: bool,
    /// profil direct Économe (l'export prend toujours le profil Export)
    live_eco: bool,
    // sorties du dernier bloc
    pub out_l: [f32; SUB],
    pub out_r: [f32; SUB],
    pub stems: Vec<[f32; SUB * 2]>, // pistes (L puis R) + retour A + retour B
    /// entrées des bus (L puis R), par index de piste
    bus_in: Vec<[f32; SUB * 2]>,
    pos: usize,
    pub shared: Arc<Shared>,
    garbage: Option<crossbeam_channel::Sender<Box<dyn Any + Send>>>,
    rec_tx: Option<crossbeam_channel::Sender<RecNote>>,
    fbl: [f32; SUB],
    fbr: [f32; SUB],
}

impl Engine {
    /// Retard de la sortie du morceau (limiteur en marche), en échantillons.
    pub fn out_latency(&self) -> usize {
        if self.song.limit_on {
            self.limiter.latency()
        } else {
            0
        }
    }

    /// Profil de qualité du rendu en cours.
    pub fn profil(&self) -> crate::dsp::Profil {
        if self.export_mode {
            crate::dsp::Profil::EXPORT
        } else {
            crate::dsp::Profil::live(self.live_eco)
        }
    }

    pub fn new(sr: f32, song: Arc<Song>, shared: Arc<Shared>) -> Engine {
        let ret_a = FxRack::new(&song.ret_a, sr);
        let ret_b = FxRack::new(&song.ret_b, sr);
        let mut e = Engine {
            sr,
            song: song.clone(),
            slots: (0..MAX_TRACKS).map(|_| TrackState::new(sr)).collect(),
            map: [usize::MAX; MAX_TRACKS],
            ret_a,
            ret_b,
            master: FxRack::new(&[], sr),
            limiter: Limiter::new(sr),
            lim_on: false,
            playing: false,
            song_mode: true,
            scene: 0,
            rep: 0,
            tick: 0.0,
            song_tick: 0.0,
            queued: None,
            loop_range: None,
            abs: 0,
            record: None,
            forge: None,
            preview: None,
            click_t: 1e9,
            click_hi: false,
            export_mode: false,
            live_eco: false,
            out_l: [0.0; SUB],
            out_r: [0.0; SUB],
            stems: vec![[0.0; SUB * 2]; MAX_TRACKS + 2],
            bus_in: vec![[0.0; SUB * 2]; MAX_TRACKS],
            pos: SUB,
            shared,
            garbage: None,
            rec_tx: None,
            fbl: [0.0; SUB],
            fbr: [0.0; SUB],
        };
        e.remap();
        // chaînes d'effets des pistes (hors temps réel : allocation permise)
        for (ti, t) in song.tracks.iter().enumerate().take(MAX_TRACKS) {
            let si = e.map[ti];
            if si != usize::MAX {
                e.slots[si].rack = FxRack::new(&t.inserts, sr);
            }
        }
        e
    }

    /// Pose la chaîne d'effets d'une piste (l'ancienne repart vers l'interface).
    pub fn attach_rack(&mut self, id: u32, rack: FxRack) {
        let si = match self.slots.iter().position(|x| x.id == Some(id)) {
            Some(si) => si,
            None => match self.slots.iter().position(|x| x.id.is_none()) {
                Some(si) => {
                    // la piste arrive avant l'instantané : on réserve le slot
                    self.slots[si].id = Some(id);
                    si
                }
                None => {
                    self.dispose(Box::new(rack));
                    return;
                }
            },
        };
        let old = std::mem::replace(&mut self.slots[si].rack, rack);
        self.dispose(Box::new(old));
    }

    pub fn set_channels(&mut self, garbage: crossbeam_channel::Sender<Box<dyn Any + Send>>, rec: crossbeam_channel::Sender<RecNote>) {
        self.garbage = Some(garbage);
        self.rec_tx = Some(rec);
    }

    fn dispose(&self, b: Box<dyn Any + Send>) {
        if let Some(g) = &self.garbage {
            let _ = g.try_send(b);
        }
        // sans canal (export), la libération se fait ici : hors temps réel, sans risque
    }

    /// Associe chaque piste du morceau à un slot d'état (sans allocation).
    fn remap(&mut self) {
        // libère les slots dont la piste a disparu
        for si in 0..self.slots.len() {
            if let Some(id) = self.slots[si].id {
                if !self.song.tracks.iter().any(|t| t.id == id) {
                    self.slots[si].id = None;
                    if let Some(s) = self.slots[si].synth.take() {
                        self.dispose(s);
                    }
                    let rack = std::mem::replace(&mut self.slots[si].rack, FxRack { slots: Vec::new() });
                    if !rack.slots.is_empty() {
                        self.dispose(Box::new(rack));
                    }
                }
            }
        }
        self.map = [usize::MAX; MAX_TRACKS];
        for (ti, t) in self.song.tracks.iter().enumerate().take(MAX_TRACKS) {
            let si = match self.slots.iter().position(|s| s.id == Some(t.id)) {
                Some(si) => si,
                None => match self.slots.iter().position(|s| s.id.is_none()) {
                    Some(si) => {
                        let s = &mut self.slots[si];
                        s.id = Some(t.id);
                        s.kit = [KitVoice::default(); KIT_VOICES];
                        s.smp.reset();
                        s.offs.clear();
                        s.duck_t = 1e9;
                        s.filt[0].reset();
                        s.filt[1].reset();
                        s.rack.reset();
                        si
                    }
                    None => continue,
                },
            };
            self.map[ti] = si;
        }
    }

    pub fn attach_synth(&mut self, id: u32, mut s: Box<Synth>) {
        s.set_bpm(self.song.bpm);
        if let Some(slot) = self.slots.iter_mut().find(|x| x.id == Some(id)) {
            if let Some(old) = slot.synth.replace(s) {
                self.dispose(old);
            }
        } else if let Some(slot) = self.slots.iter_mut().find(|x| x.id.is_none()) {
            // la piste arrive avant l'instantané : on réserve le slot
            slot.id = Some(id);
            slot.synth = Some(s);
        } else {
            self.dispose(s);
        }
    }

    pub fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::SetSong(s) => {
                let old = std::mem::replace(&mut self.song, s);
                self.ret_a.update(&self.song.ret_a);
                self.ret_b.update(&self.song.ret_b);
                self.remap();
                for sl in self.slots.iter_mut() {
                    if let Some(sy) = sl.synth.as_mut() {
                        sy.set_bpm(self.song.bpm);
                    }
                }
                if let Some(f) = self.forge.as_mut() {
                    f.set_bpm(self.song.bpm);
                }
                if self.scene >= self.song.scenes.len() {
                    self.scene = 0;
                    self.tick = 0.0;
                }
                self.dispose(Box::new(old));
            }
            Cmd::AttachSynth(id, s) => self.attach_synth(id, s),
            Cmd::SetTrackPatch(id, pp) => {
                let back: Option<Box<PreparedPatch>>;
                if let Some(slot) = self.slots.iter_mut().find(|x| x.id == Some(id)) {
                    if let Some(sy) = slot.synth.as_mut() {
                        back = Some(sy.set_patch(pp));
                    } else {
                        back = Some(pp);
                    }
                } else {
                    back = Some(pp);
                }
                if let Some(b) = back {
                    self.dispose(b);
                }
            }
            Cmd::Play { scene, song_mode } => self.play(scene, song_mode),
            Cmd::Stop => self.stop(),
            Cmd::QueueScene(i) => {
                if self.playing {
                    self.queued = Some(i);
                } else {
                    self.scene = i.min(self.song.scenes.len().saturating_sub(1));
                }
            }
            Cmd::SetSongMode(b) => self.song_mode = b,
            Cmd::SetLoop(l) => {
                self.loop_range = l.filter(|l| l.2 > l.1);
                if let Some((sc, a, b)) = self.loop_range {
                    // on saute tout de suite dans la boucle
                    if self.playing && (sc != self.scene || self.tick < a as f64 || self.tick >= b as f64) {
                        self.queued = None;
                        self.scene = sc.min(self.song.scenes.len().saturating_sub(1));
                        self.rep = 0;
                        self.tick = a as f64;
                        self.song_tick = self.song.scenes[..self.scene].iter().map(|s| (s.len * s.repeats as i64) as f64).sum::<f64>() + a as f64;
                        self.all_off();
                    }
                }
            }
            Cmd::TrackNote { id, key, vel, on } => self.live_note(id, key, vel, on),
            Cmd::SetRecord(r) => self.record = r,
            Cmd::ForgePatch(pp) => {
                if let Some(f) = self.forge.as_mut() {
                    let old = f.set_patch(pp);
                    self.dispose(old);
                } else {
                    self.dispose(pp);
                }
            }
            Cmd::ForgeSynth(s) => {
                if let Some(old) = self.forge.replace(s) {
                    self.dispose(old);
                }
            }
            Cmd::ForgeNote { key, vel, on } => {
                if let Some(f) = self.forge.as_mut() {
                    if on { f.note_on(key, vel) } else { f.note_off(key) }
                }
            }
            Cmd::ForgeAllOff => {
                if let Some(f) = self.forge.as_mut() {
                    f.all_notes_off();
                }
            }
            Cmd::ForgeCtl { mw, pb, at } => {
                if let Some(f) = self.forge.as_mut() {
                    f.set_mod_wheel(mw);
                    f.set_pitch_bend(pb);
                    f.set_aftertouch(at);
                }
            }
            Cmd::PreviewSample(s) => {
                let old = std::mem::replace(&mut self.preview, s.map(|x| (x, 0.0)));
                if let Some((o, _)) = old {
                    self.dispose(Box::new(o));
                }
            }
            Cmd::SetLiveEco(b) => self.live_eco = b,
            Cmd::SetTrackRack(id, r) => self.attach_rack(id, r),
            Cmd::SetMasterRack(r) => {
                let old = std::mem::replace(&mut self.master, r);
                self.dispose(Box::new(old));
            }
            Cmd::Panic => {
                for sl in self.slots.iter_mut() {
                    if let Some(s) = sl.synth.as_mut() {
                        s.panic();
                    }
                    sl.kit = [KitVoice::default(); KIT_VOICES];
                    sl.smp.reset();
                    sl.offs.clear();
                }
                if let Some(f) = self.forge.as_mut() {
                    f.panic();
                }
                self.preview = None;
            }
        }
    }

    pub fn play(&mut self, scene: usize, song_mode: bool) {
        // remise à zéro complète : rendu reproductible
        for sl in self.slots.iter_mut() {
            if let Some(s) = sl.synth.as_mut() {
                s.reset();
            }
            sl.kit = [KitVoice::default(); KIT_VOICES];
            sl.smp.reset();
            sl.offs.clear();
            sl.live.clear();
            sl.duck_t = 1e9;
            sl.filt[0].reset();
            sl.filt[1].reset();
            sl.rack.reset();
            sl.g_l = 0.0;
            sl.g_r = 0.0;
            sl.g_a = 0.0;
            sl.g_b = 0.0;
            sl.snap = true;
        }
        self.ret_a.reset();
        self.ret_b.reset();
        self.master.reset();
        self.limiter.reset();
        self.scene = scene.min(self.song.scenes.len().saturating_sub(1));
        self.song_tick = self.song.scenes[..self.scene].iter().map(|s| (s.len * s.repeats as i64) as f64).sum();
        self.rep = 0;
        self.tick = 0.0;
        self.queued = None;
        self.abs = 0;
        self.song_mode = song_mode;
        // boucle d'édition sur cette scène : on part de son début
        if let Some((_, a, _)) = self.loop_range.filter(|l| l.0 == self.scene) {
            self.tick = a as f64;
            self.song_tick += a as f64;
        }
        self.playing = !self.song.scenes.is_empty();
        self.pos = SUB;
        self.click_t = 1e9;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.all_off();
    }

    /// Coupe les notes en cours (synthés et kits) sans arrêter le transport.
    fn all_off(&mut self) {
        for sl in self.slots.iter_mut() {
            if let Some(s) = sl.synth.as_mut() {
                s.all_notes_off();
            }
            sl.offs.clear();
            sl.smp.release_all();
            for v in sl.kit.iter_mut() {
                if v.active {
                    v.fade = 1.0;
                }
            }
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    fn live_note(&mut self, id: u32, key: u8, vel: f32, on: bool) {
        let Some(ti) = self.song.tracks.iter().position(|t| t.id == id) else { return };
        let si = self.map.get(ti).copied().unwrap_or(usize::MAX);
        if si == usize::MAX {
            return;
        }
        let pat = self.song.scenes.get(self.scene).and_then(|s| s.patterns.get(ti).copied().flatten()).unwrap_or(0);
        let tick = self.tick as i64 + self.song.scenes.get(self.scene).map(|s| s.start).unwrap_or(0);
        let plen = self.song.tracks[ti].patterns.get(pat).map(|p| p.len_ticks()).unwrap_or(BAR);
        let local = tick.rem_euclid(plen);
        let slot = &mut self.slots[si];
        slot.push_ev(Ev { off: 0, key, vel, on, len: -1 });
        if self.playing && self.record == Some(id) {
            if on {
                if slot.live.len() < 32 {
                    slot.live.push((key, vel, local, pat));
                }
            } else if let Some(i) = slot.live.iter().position(|x| x.0 == key) {
                let (k, v, start, p) = slot.live.swap_remove(i);
                let len = (local - start).rem_euclid(plen).max(PPQ / 16);
                if let Some(tx) = &self.rec_tx {
                    let _ = tx.try_send(RecNote { track: id, pattern: p, start, len, key: k, vel: v });
                }
            }
        }
    }

    pub fn forge_mut(&mut self) -> Option<&mut Synth> {
        self.forge.as_deref_mut()
    }

    /// Remplit `l`/`r` (écrase), taille quelconque.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len().min(r.len());
        let mut i = 0;
        while i < n {
            if self.pos >= SUB {
                self.render_block();
                self.pos = 0;
            }
            let take = (SUB - self.pos).min(n - i);
            l[i..i + take].copy_from_slice(&self.out_l[self.pos..self.pos + take]);
            r[i..i + take].copy_from_slice(&self.out_r[self.pos..self.pos + take]);
            self.pos += take;
            i += take;
        }
    }

    /// Collecte les débuts de notes de chaque piste dans [t0, t1) de la scène courante.
    fn collect(&mut self, scene: usize, t0: f64, t1: f64, sample_base: usize, tps: f64) {
        let song = self.song.clone();
        let Some(sc) = song.scenes.get(scene) else { return };
        for (ti, t) in song.tracks.iter().enumerate().take(MAX_TRACKS) {
            let si = self.map[ti];
            if si == usize::MAX {
                continue;
            }
            if t.bus {
                continue;
            }
            let Some(pi) = sc.patterns.get(ti).copied().flatten() else { continue };
            let Some(p) = t.patterns.get(pi) else { continue };
            let plen = p.len_ticks() as f64;
            // départ décalé : la scène lit le pattern à partir de sa mesure `start`
            let sh = sc.start as f64;
            // la scène peut être plus longue que le pattern : il boucle
            let mut base = ((t0 + sh) / plen).floor() * plen - sh;
            while base < t1 {
                for nt in &p.notes {
                    let st = base + (nt.start + swing_offset(nt.start, song.swing, song.swing8)) as f64;
                    if st >= t0 && st < t1 && st < sc.len as f64 {
                        let off = sample_base + ((st - t0) / tps).floor() as usize;
                        let slot = &mut self.slots[si];
                        slot.push_ev(Ev { off: off.min(SUB - 1), key: nt.key, vel: nt.vel, on: true, len: nt.len });
                    }
                }
                base += plen;
            }
        }
    }

    pub fn render_block(&mut self) {
        let sr = self.sr;
        let song = self.song.clone();
        let tps = song.bpm as f64 / 60.0 * PPQ as f64 / sr as f64; // ticks par échantillon
        let started = std::time::Instant::now();

        // --- séquence ---
        if self.playing && !song.scenes.is_empty() {
            let mut done = 0usize;
            while done < SUB {
                let sc = &song.scenes[self.scene.min(song.scenes.len() - 1)];
                // boucle d'édition sur cette scène (ignorée si une autre scène est demandée)
                let lp = self.loop_range.filter(|l| l.0 == self.scene && self.queued.is_none()).map(|l| (l.1 as f64, (l.2 as f64).min(sc.len as f64)));
                let end = lp.map(|l| l.1).unwrap_or(sc.len as f64);
                let remain_ticks = end - self.tick;
                let remain_samples = (remain_ticks / tps).ceil().max(1.0) as usize;
                let n = remain_samples.min(SUB - done);
                let t0 = self.tick;
                let t1 = t0 + n as f64 * tps;
                // métronome
                if song.metronome && !self.export_mode {
                    let b0 = (t0 / PPQ as f64).ceil();
                    if b0 * (PPQ as f64) < t1 {
                        self.click_t = -(((b0 * PPQ as f64 - t0) / tps) as f32 + done as f32);
                        self.click_hi = (b0 as i64) % 4 == 0;
                    }
                }
                self.collect(self.scene, t0, t1, done, tps);
                self.tick = t1;
                self.song_tick += n as f64 * tps;
                done += n;
                if let Some((a, b)) = lp {
                    if self.tick >= b - 1e-6 {
                        self.tick = a;
                        self.song_tick -= b - a;
                        continue;
                    }
                }
                if self.tick >= sc.len as f64 - 1e-6 {
                    // fin d'itération de la scène
                    self.tick = 0.0;
                    self.rep += 1;
                    if let Some(q) = self.queued.take() {
                        self.scene = q.min(song.scenes.len() - 1);
                        self.rep = 0;
                        self.song_tick = song.scenes[..self.scene].iter().map(|s| (s.len * s.repeats as i64) as f64).sum();
                    } else if self.song_mode && self.rep >= sc.repeats && !sc.hold {
                        self.rep = 0;
                        if self.scene + 1 < song.scenes.len() {
                            self.scene += 1;
                        } else {
                            self.playing = false;
                            if !self.export_mode {
                                self.scene = 0;
                                self.song_tick = 0.0;
                            }
                            for sl in self.slots.iter_mut() {
                                if let Some(s) = sl.synth.as_mut() {
                                    s.all_notes_off();
                                }
                            }
                            break;
                        }
                    }
                }
            }
        }

        // --- déclencheurs de sidechain (début de notes) ---
        for si in 0..self.slots.len() {
            let sl = &mut self.slots[si];
            sl.ntrig = 0;
            for e in 0..sl.nev {
                if sl.evs[e].on && sl.ntrig < 16 {
                    sl.trig[sl.ntrig] = sl.evs[e].off;
                    sl.ntrig += 1;
                }
            }
        }

        self.out_l = [0.0; SUB];
        self.out_r = [0.0; SUB];
        let mut bus_a = [[0.0f32; SUB]; 2];
        let mut bus_b = [[0.0f32; SUB]; 2];
        let smooth = 1.0 - (-1.0 / (0.005 * sr)).exp();
        for (ti, t) in song.tracks.iter().enumerate().take(MAX_TRACKS) {
            if t.bus {
                self.bus_in[ti] = [0.0; SUB * 2];
            }
        }

        for &ti in &song.order {
            let t = &song.tracks[ti];
            let si = self.map[ti];
            if si == usize::MAX {
                continue;
            }
            // automation : valeur au tick courant du clip actif dans la scène (il boucle sur sa propre longueur)
            let scene = song.scenes.get(self.scene);
            let clip = scene.and_then(|s| s.autos.get(ti).copied().flatten()).and_then(|c| t.autos.get(c));
            let mut vol = t.vol;
            let mut pan = t.pan;
            let mut filt = t.filter;
            let mut send_a = t.send_a;
            let mut send_b = t.send_b;
            // automation des effets : (rang dans la chaîne, réglage, valeur)
            let mut ins_auto = [(0usize, 0usize, 0.0f32); 32];
            let mut nia = 0usize;
            let mut duck_amt = t.sc_amount;
            let mut macros: [Option<f32>; 8] = [None; 8];
            if let (Some(c), true) = (clip, self.playing) {
                let local = (self.tick + scene.map(|s| s.start).unwrap_or(0) as f64).rem_euclid(c.len_ticks() as f64);
                for lane in &c.lanes {
                    if lane.values.is_empty() {
                        continue;
                    }
                    let v = lane.value_at(local);
                    match lane.target {
                        AutoTarget::Volume => vol = (v * 1.25) * (v * 1.25),
                        AutoTarget::Pan => pan = v * 2.0 - 1.0,
                        AutoTarget::Filter => filt = v * 2.0 - 1.0,
                        AutoTarget::SendA => send_a = v,
                        AutoTarget::SendB => send_b = v,
                        AutoTarget::Macro(m) => macros[m as usize % 8] = Some(v),
                        // anciennes lanes : converties à l'ouverture du projet
                        AutoTarget::Fx(_) => {}
                        AutoTarget::Duck => duck_amt = v,
                        AutoTarget::Insert(id, pi) => {
                            if let Some(j) = t.inserts.iter().position(|s| s.id == id) {
                                if let Some(d) = t.inserts[j].kind.params().get(pi as usize) {
                                    if nia < ins_auto.len() {
                                        ins_auto[nia] = (j, pi as usize, d.norm_to_value(v));
                                        nia += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let audible = t.audible;
            let target_vol = if audible { vol } else { 0.0 };
            let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
            let (pl, pr) = (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2);
            let tl = target_vol * pl;
            let tr = target_vol * pr;
            let ta = if audible { send_a } else { 0.0 };
            let tb = if audible { send_b } else { 0.0 };

            // déclencheurs de la source de sidechain
            let mut sc_trig = [usize::MAX; 16];
            let mut nsc = 0;
            if let Some(src) = t.sc_source {
                let ssi = self.map.get(src).copied().unwrap_or(usize::MAX);
                if ssi != usize::MAX {
                    let s = &self.slots[ssi];
                    for k in 0..s.ntrig {
                        sc_trig[k] = s.trig[k];
                    }
                    nsc = s.ntrig;
                }
            }

            // clés sidechain : sortie de la chaîne de la source, avant son volume
            // (une source pas encore rendue dans ce bloc donne son bloc précédent)
            let mut keybuf = [[0.0f32; SUB * 2]; MAX_INSERTS];
            let mut nkey = 0usize;
            for &(_, src) in t.keys.iter().take(MAX_INSERTS) {
                let ssi = self.map.get(src).copied().unwrap_or(usize::MAX);
                if ssi != usize::MAX {
                    keybuf[nkey][..SUB].copy_from_slice(&self.slots[ssi].bl);
                    keybuf[nkey][SUB..].copy_from_slice(&self.slots[ssi].br);
                }
                nkey += 1;
            }

            let abs = self.abs;
            let q = self.profil();
            let taps = q.taps;
            let slot = &mut self.slots[si];
            if t.bus {
                slot.bl.copy_from_slice(&self.bus_in[ti][..SUB]);
                slot.br.copy_from_slice(&self.bus_in[ti][SUB..]);
            } else {
                slot.bl = [0.0; SUB];
                slot.br = [0.0; SUB];
            }
            // tri des événements par position (insertion)
            for i in 1..slot.nev {
                let mut j = i;
                while j > 0 && slot.evs[j - 1].off > slot.evs[j].off {
                    slot.evs.swap(j - 1, j);
                    j -= 1;
                }
            }
            if t.kit {
                render_kit(slot, &t.pads, sr, taps);
            } else if let Some((ss, smp)) = &t.sampler {
                let TrackState { smp: st, evs, nev, offs, bl, br, .. } = slot;
                let mut run = SmpRun { st, s: ss, smp: smp.as_deref(), sr, taps };
                play_events(&mut run, &evs[..*nev], offs, bl, br, abs, tps);
            } else if let Some(mut sy) = slot.synth.take() {
                sy.set_profil(q);
                // une saturation suit le synthé : pas de marge d'harmoniques
                let nl = t.inserts.iter().any(|s| {
                    s.on && match s.kind {
                        FxType::TrackDist => s.p.get(2).copied().unwrap_or(0.0) > 0.001,
                        FxType::Distortion => s.p.get(7).copied().unwrap_or(0.0) > 0.001,
                        _ => false,
                    }
                });
                sy.set_ext_nl(nl);
                for (m, v) in macros.iter().enumerate() {
                    sy.set_macro_override(m, *v);
                }
                play_events(sy.as_mut(), &slot.evs[..slot.nev], &mut slot.offs, &mut slot.bl, &mut slot.br, abs, tps);
                slot.synth = Some(sy);
            }
            slot.nev = 0;

            // insert : filtre one-knob
            // (réglage lissé échantillon par échantillon, coupure recalculée tous les 8)
            if filt.abs() > 0.01 || slot.filt_s.abs() > 0.01 {
                let mut kc = (0usize, 20000.0f32);
                for k in 0..SUB {
                    slot.filt_s += (filt - slot.filt_s) * smooth;
                    if (filt - slot.filt_s).abs() < 1e-6 {
                        slot.filt_s = filt;
                    }
                    let fs = slot.filt_s;
                    if k % 8 == 0 {
                        kc = if fs < 0.0 { (0usize, 20000.0 * (60.0f32 / 20000.0).powf(-fs)) } else { (2usize, 20.0 * (8000.0f32 / 20.0).powf(fs)) };
                    }
                    if fs.abs() > 0.01 {
                        slot.bl[k] = slot.filt[0].tick(slot.bl[k], kc.0, kc.1, 0.15, 0.0);
                        slot.br[k] = slot.filt[1].tick(slot.br[k], kc.0, kc.1, 0.15, 0.0);
                    }
                }
            }
            // chaîne d'effets de la piste (contournée tant que la bonne structure n'est pas arrivée)
            let same = slot.rack.slots.len() == t.inserts.len() && slot.rack.slots.iter().zip(&t.inserts).all(|(a, b)| a.id == b.id && a.kind == b.kind);
            if same && !t.inserts.is_empty() {
                slot.rack.update(&t.inserts);
                for &(j, pi, v) in &ins_auto[..nia] {
                    slot.rack.set_effective(j, pi, v);
                }
                for (k, &(j, _)) in t.keys.iter().take(nkey).enumerate() {
                    let (kl, kr) = keybuf[k].split_at(SUB);
                    slot.rack.set_key(j, Some((kl, kr)));
                }
                slot.rack.process(&mut slot.bl, &mut slot.br, &FxCtx { sr, bpm: song.bpm, dist_x8: q.dist_x8 });
            }
            // gain, pan, sidechain, sends
            let rel = (t.sc_release.max(0.01) * sr) as f32;
            let mut pk = 0.0f32;
            let stem = &mut self.stems[ti];
            // au départ (Play, export), les gains partent de leur valeur : pas de fondu qui adoucit la 1re attaque
            if slot.snap {
                (slot.g_l, slot.g_r, slot.g_a, slot.g_b) = (tl, tr, ta, tb);
            }
            slot.snap = false;
            for k in 0..SUB {
                for q in 0..nsc {
                    if sc_trig[q] == k {
                        slot.duck_t = 0.0;
                    }
                }
                let duck = if nsc > 0 || slot.duck_t < rel {
                    let x = slot.duck_t / rel;
                    if x < 1.0 { 1.0 - duck_amt * (1.0 - x) * (1.0 - x) } else { 1.0 }
                } else {
                    1.0
                };
                if t.sc_source.is_some() {
                    slot.duck_t += 1.0;
                }
                slot.g_l += (tl - slot.g_l) * smooth;
                slot.g_r += (tr - slot.g_r) * smooth;
                slot.g_a += (ta - slot.g_a) * smooth;
                slot.g_b += (tb - slot.g_b) * smooth;
                let yl = slot.bl[k] * slot.g_l * duck;
                let yr = slot.br[k] * slot.g_r * duck;
                if let Some(pb) = t.parent {
                    self.bus_in[pb][k] += yl;
                    self.bus_in[pb][SUB + k] += yr;
                } else {
                    self.out_l[k] += yl;
                    self.out_r[k] += yr;
                }
                bus_a[0][k] += yl * slot.g_a;
                bus_a[1][k] += yr * slot.g_a;
                bus_b[0][k] += yl * slot.g_b;
                bus_b[1][k] += yr * slot.g_b;
                stem[k] = yl;
                stem[SUB + k] = yr;
                pk = pk.max(yl.abs()).max(yr.abs());
            }
            bump_peak(&self.shared.peaks[ti], pk);
        }
        // les fins de notes d'une piste muette continuent d'avancer (aucun traitement requis)

        // --- retours ---
        let ctx = FxCtx { sr, bpm: song.bpm, dist_x8: self.profil().dist_x8 };
        let (al, ar) = bus_a.split_at_mut(1);
        self.ret_a.process(&mut al[0], &mut ar[0], &ctx);
        let (bl, br) = bus_b.split_at_mut(1);
        self.ret_b.process(&mut bl[0], &mut br[0], &ctx);
        for k in 0..SUB {
            let a_l = bus_a[0][k] * song.ret_a_gain;
            let a_r = bus_a[1][k] * song.ret_a_gain;
            let b_l = bus_b[0][k] * song.ret_b_gain;
            let b_r = bus_b[1][k] * song.ret_b_gain;
            self.out_l[k] += a_l + b_l;
            self.out_r[k] += a_r + b_r;
            self.stems[MAX_TRACKS][k] = a_l;
            self.stems[MAX_TRACKS][SUB + k] = a_r;
            self.stems[MAX_TRACKS + 1][k] = b_l;
            self.stems[MAX_TRACKS + 1][SUB + k] = b_r;
        }

        // --- master ---
        self.master.process(&mut self.out_l, &mut self.out_r, &ctx);
        for k in 0..SUB {
            self.out_l[k] *= song.master_gain;
            self.out_r[k] *= song.master_gain;
        }
        // limiteur true-peak (optionnel) : en marche, la sortie du morceau est retardée de sa latence
        if song.limit_on != self.lim_on {
            self.lim_on = song.limit_on;
            self.limiter.reset();
        }
        if self.lim_on {
            self.limiter.process(&mut self.out_l, &mut self.out_r, song.limit_ceil_db);
        }

        // --- hors morceau : Forge, aperçu, métronome (jamais exportés) ---
        if !self.export_mode {
            let ql = self.profil();
            if let Some(f) = self.forge.as_mut() {
                f.set_profil(ql);
                f.process(&mut self.fbl, &mut self.fbr);
                let mut pk = 0.0f32;
                for k in 0..SUB {
                    self.out_l[k] += self.fbl[k];
                    self.out_r[k] += self.fbr[k];
                    pk = pk.max(self.fbl[k].abs());
                }
                bump_peak(&self.shared.forge_peak, pk);
            }
            if let Some((s, pos)) = self.preview.as_mut() {
                let rate = s.sr as f64 / sr as f64;
                let kern = crate::dsp::resample::kernel(ql.taps);
                let (lv, sc, inv) = crate::dsp::resample::pick(rate, s.levels());
                let (cl, cr) = s.level(lv);
                for k in 0..SUB {
                    let i = *pos as usize;
                    if i + 1 >= s.len() {
                        break;
                    }
                    let [yl, yr] = crate::dsp::resample::read(kern, [cl, cr], *pos * inv, sc, crate::dsp::resample::Edge::Zero);
                    self.out_l[k] += yl * 0.8;
                    self.out_r[k] += yr * 0.8;
                    *pos += rate;
                }
                if *pos as usize + 1 >= s.len() {
                    if let Some((o, _)) = self.preview.take() {
                        self.dispose(Box::new(o));
                    }
                }
            }
            if self.click_t < 0.05 * sr {
                let f = if self.click_hi { 1760.0 } else { 1320.0 };
                for k in 0..SUB {
                    let t = self.click_t + k as f32;
                    if t >= 0.0 && t < 0.03 * sr {
                        let env = 1.0 - t / (0.03 * sr);
                        let v = (2.0 * std::f32::consts::PI * f * t / sr).sin() * env * env * 0.35;
                        self.out_l[k] += v;
                        self.out_r[k] += v;
                    }
                }
                self.click_t += SUB as f32;
            }
        }

        let mut ml = 0.0f32;
        let mut mr = 0.0f32;
        for k in 0..SUB {
            ml = ml.max(self.out_l[k].abs());
            mr = mr.max(self.out_r[k].abs());
        }
        bump_peak(&self.shared.peaks[MAX_TRACKS], ml);
        bump_peak(&self.shared.peaks[MAX_TRACKS + 1], mr);
        self.abs += SUB as u64;
        let sh = &self.shared;
        sh.playing.store(self.playing, Ordering::Relaxed);
        sh.scene.store(self.scene, Ordering::Relaxed);
        sh.queued.store(self.queued.unwrap_or(usize::MAX), Ordering::Relaxed);
        sh.scene_tick.store(self.tick as i64, Ordering::Relaxed);
        sh.song_tick.store(self.song_tick as i64, Ordering::Relaxed);
        sh.rep.store(self.rep, Ordering::Relaxed);
        if !self.export_mode {
            let used = started.elapsed().as_secs_f32() / (SUB as f32 / sr);
            let prev = f32::from_bits(sh.cpu.load(Ordering::Relaxed));
            sh.cpu.store((prev * 0.95 + used * 0.05).to_bits(), Ordering::Relaxed);
        }
    }
}

/// Instrument joué note à note : synthé Forge ou sampler.
trait Inst {
    fn on(&mut self, key: u8, vel: f32);
    fn off(&mut self, key: u8);
    /// écrit (remplace) le rendu
    fn run(&mut self, l: &mut [f32], r: &mut [f32]);
}
impl Inst for Synth {
    fn on(&mut self, key: u8, vel: f32) {
        self.note_on(key, vel);
    }
    fn off(&mut self, key: u8) {
        self.note_off(key);
    }
    fn run(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.process(l, r);
    }
}
struct SmpRun<'a> {
    st: &'a mut SamplerState,
    s: &'a SamplerSettings,
    smp: Option<&'a StereoSample>,
    sr: f32,
    taps: usize,
}
impl Inst for SmpRun<'_> {
    fn on(&mut self, key: u8, vel: f32) {
        if let Some(smp) = self.smp {
            self.st.note_on(self.s, smp, self.sr, key, vel);
        }
    }
    fn off(&mut self, key: u8) {
        self.st.note_off(key);
    }
    fn run(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.st.process(self.s, self.smp, self.sr, self.taps, l, r);
    }
}

/// Joue les notes du bloc et les fins de notes en attente, au sample près.
fn play_events(inst: &mut dyn Inst, evs: &[Ev], offs: &mut Vec<(u64, u8)>, bl: &mut [f32; SUB], br: &mut [f32; SUB], abs: u64, tps: f64) {
    let mut cursor = 0usize;
    let mut e = 0usize;
    loop {
        // prochaine fin de note dans le bloc
        let next_off = offs.iter().enumerate().filter(|(_, (s, _))| *s < abs + SUB as u64).min_by_key(|(_, (s, _))| *s).map(|(i, (s, k))| (i, (s.saturating_sub(abs)) as usize, *k));
        let next_on = evs.get(e).map(|ev| ev.off);
        let at = match (next_off, next_on) {
            (Some((_, o, _)), Some(n)) => o.min(n),
            (Some((_, o, _)), None) => o,
            (None, Some(n)) => n,
            (None, None) => SUB,
        }
        .max(cursor)
        .min(SUB);
        if at > cursor {
            inst.run(&mut bl[cursor..at], &mut br[cursor..at]);
            cursor = at;
        }
        if at >= SUB {
            break;
        }
        if let Some((i, o, k)) = next_off {
            if o <= at {
                inst.off(k);
                offs.swap_remove(i);
                continue;
            }
        }
        let ev = evs[e];
        e += 1;
        if ev.on {
            inst.on(ev.key, ev.vel);
            if ev.len > 0 {
                let len_s = (ev.len as f64 / tps).max(1.0) as u64;
                // relance de la même note : on annule l'ancienne fin
                offs.retain(|(_, k)| *k != ev.key);
                if offs.len() < offs.capacity() {
                    offs.push((abs + ev.off as u64 + len_s, ev.key));
                }
            }
        } else {
            inst.off(ev.key);
        }
    }
}

fn render_kit(slot: &mut TrackState, pads: &[PadRt], sr: f32, taps: usize) {
    let kern = crate::dsp::resample::kernel(taps);
    let mut e = 0;
    for k in 0..SUB {
        while e < slot.nev && slot.evs[e].off <= k {
            let ev = slot.evs[e];
            e += 1;
            if !ev.on {
                continue;
            }
            let pi = ev.key as usize;
            let Some(pad) = pads.get(pi) else { continue };
            let Some(s) = &pad.sample else { continue };
            // choke : coupe les voix du même groupe
            if pad.choke > 0 {
                for v in slot.kit.iter_mut() {
                    if v.active && v.choke == pad.choke {
                        v.fade = 1.0;
                    }
                }
            }
            let vi = slot
                .kit
                .iter()
                .position(|v| !v.active)
                .unwrap_or_else(|| (0..KIT_VOICES).min_by(|&a, &b| slot.kit[a].env.partial_cmp(&slot.kit[b].env).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0));
            let a = (pad.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
            let g = pad.level * ev.vel;
            let rate = s.sr as f64 / sr as f64 * 2f64.powf(pad.tune as f64 / 12.0);
            slot.kit[vi] = KitVoice {
                active: true,
                pad: pi,
                pos: if pad.reverse { (s.len() as f64 - 2.0).max(0.0) } else { 0.0 },
                rate,
                gain_l: g * a.cos() * std::f32::consts::SQRT_2,
                gain_r: g * a.sin() * std::f32::consts::SQRT_2,
                decay_k: if pad.decay > 0.0 { (-1.0 / (pad.decay * sr * 0.25)).exp() } else { 1.0 },
                env: 1.0,
                fade: 0.0,
                reverse: pad.reverse,
                choke: pad.choke,
            };
        }
        for v in slot.kit.iter_mut() {
            if !v.active {
                continue;
            }
            let Some(s) = pads.get(v.pad).and_then(|p| p.sample.as_ref()) else {
                v.active = false;
                continue;
            };
            let i = v.pos as usize;
            if i + 1 >= s.len() || v.pos < 0.0 {
                v.active = false;
                continue;
            }
            let mut g = v.env;
            if v.fade > 0.0 {
                v.fade -= 1.0 / (0.003 * sr);
                if v.fade <= 0.0 {
                    v.active = false;
                    continue;
                }
                g *= v.fade;
            }
            // lecture sinc (mips au-delà d'une octave vers le haut)
            let (lv, sc, inv) = crate::dsp::resample::pick(v.rate, s.levels());
            let (cl, cr) = s.level(lv);
            let [yl, yr] = crate::dsp::resample::read(kern, [cl, cr], v.pos * inv, sc, crate::dsp::resample::Edge::Zero);
            slot.bl[k] += yl * v.gain_l * g;
            slot.br[k] += yr * v.gain_r * g;
            v.env *= v.decay_k;
            if v.env < 1e-4 {
                v.active = false;
            }
            if v.reverse { v.pos -= v.rate } else { v.pos += v.rate }
        }
    }
}

/// Banc de mesure : un pad de kit déclenché une fois, accordé de `tune` demi-tons.
#[cfg(test)]
pub fn rendu_pad(s: Arc<StereoSample>, tune: f32, sr: f32, taps: usize, n: usize) -> Vec<f32> {
    let pads = vec![PadRt { sample: Some(s), level: 1.0, pan: 0.0, tune, decay: 0.0, reverse: false, choke: 0 }];
    let mut slot = TrackState::new(sr);
    let mut out = Vec::with_capacity(n + SUB);
    while out.len() < n {
        slot.bl = [0.0; SUB];
        slot.br = [0.0; SUB];
        slot.nev = 0;
        if out.is_empty() {
            slot.evs[0] = Ev { off: 0, key: 0, vel: 1.0, on: true, len: 0 };
            slot.nev = 1;
        }
        render_kit(&mut slot, &pads, sr, taps);
        out.extend_from_slice(&slot.bl);
    }
    out
}

/// Construit un synthé de piste (côté interface : alloue).
pub fn make_track_synth(patch: &Patch, sr: f32) -> Box<Synth> {
    Box::new(Synth::new(sr, PreparedPatch::new(patch.clone(), sr, true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::patch::Patch;

    fn engine_for(p: &Project, sr: f32) -> Engine {
        let kick = Arc::new(StereoSample::new("k".into(), (0..4000).map(|i| (i as f32 * 0.05).sin() * (1.0 - i as f32 / 4000.0)).collect(), vec![0.1; 4000], sr));
        let song = Arc::new(Song::build(p, &mut |_s: &str| Some(kick.clone())));
        let mut e = Engine::new(sr, song, Shared::new());
        for t in &p.tracks {
            if let TrackKind::Synth { preset, .. } = &t.kind {
                let (patch, _) = Patch::from_file(&preset.0, None);
                e.attach_synth(t.id, make_track_synth(&patch, sr));
            }
        }
        e.export_mode = true;
        e
    }

    fn render(p: &Project, chunk: usize) -> Vec<f32> {
        render_from(p, 0, chunk)
    }

    fn render_from(p: &Project, scene: usize, chunk: usize) -> Vec<f32> {
        let sr = 48000.0;
        let mut e = engine_for(p, sr);
        e.play(scene, true);
        let mut out = Vec::new();
        let mut l = vec![0.0; chunk];
        let mut r = vec![0.0; chunk];
        for _ in 0..(sr as usize * 6 / chunk) {
            e.process(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
        out
    }

    #[test]
    fn export_independant_du_reglage_direct() {
        // scène « Drop » (basse jouée), LFO sur la coupure de la basse, Distortion en insert
        let mut p = Project::demo();
        for t in p.tracks.iter_mut() {
            match &mut t.kind {
                TrackKind::Kit { pads } => {
                    for pd in pads.iter_mut() {
                        pd.sample = Some("x".into());
                    }
                }
                TrackKind::Synth { preset, .. } => {
                    preset.0.p.insert("lfo1.sync".into(), 0.0);
                    preset.0.p.insert("lfo1.rate".into(), 7.0);
                    preset.0.mods.push(crate::dsp::patch::ModRowFile { src: crate::params::ModSrc::Lfo(0), dst: "filt1.cutoff".into(), amt: 0.3, bipolar: true, aux: None, curve: 0.0, bypass: false });
                }
                _ => {}
            }
            if !t.is_kit() {
                t.add_insert(FxType::TrackDist, &[("drive", 0.5)]);
            }
        }
        let rendre = |eco: bool, export: bool| {
            let sr = 48000.0;
            let mut e = engine_for(&p, sr);
            e.export_mode = export;
            e.handle(Cmd::SetLiveEco(eco));
            e.play(1, false);
            let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
            let mut out = Vec::new();
            for _ in 0..(sr as usize * 4 / 256) {
                e.process(&mut l, &mut r);
                out.extend_from_slice(&l);
                out.extend_from_slice(&r);
            }
            out
        };
        let (a, b) = (rendre(false, true), rendre(true, true));
        assert!(a.iter().any(|x| x.abs() > 0.01), "silence");
        assert!(a == b, "l'export dépend du réglage direct");
        // le profil Export est bien appliqué (différent du direct)
        assert!(a != rendre(false, false), "export rendu comme le direct");
    }

    #[test]
    fn rendu_identique_quel_que_soit_le_buffer() {
        let mut p = Project::demo();
        for t in p.tracks.iter_mut() {
            if let TrackKind::Kit { pads } = &mut t.kind {
                for pd in pads.iter_mut() {
                    pd.sample = Some("x".into());
                }
            }
        }
        p.swing = 0.4;
        let a = render(&p, 48);
        let b = render(&p, 480);
        let n = a.len().min(b.len());
        assert!(n > 200000);
        let mut peak = 0.0f32;
        for i in 0..n {
            assert!((a[i] - b[i]).abs() < 1e-6, "diff à {i}");
            peak = peak.max(a[i].abs());
        }
        assert!(peak > 0.05, "silence ? {peak}");
    }

    #[test]
    fn ordre_des_parametres_d_effets() {
        let ids = |k: FxType| k.params().iter().map(|d| d.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(FxType::Distortion), ["mode", "drive", "bias", "fmode", "ftype", "ffreq", "fq", "mix", "out"]);
        assert_eq!(ids(FxType::Eq), ["ltype", "lfreq", "lq", "lgain", "htype", "hfreq", "hq", "hgain"]);
        assert_eq!(ids(FxType::Chorus), ["rate", "delay", "depth", "feedback", "lpf", "mix"]);
        assert_eq!(ids(FxType::Comp), ["threshold", "ratio", "attack", "release", "knee", "gain", "multiband", "mix"]);
    }

    fn kit_project() -> Project {
        let mut p = Project::demo();
        for t in p.tracks.iter_mut() {
            if let TrackKind::Kit { pads } = &mut t.kind {
                for pd in pads.iter_mut() {
                    pd.sample = Some("x".into());
                }
            }
        }
        p
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn scene_qui_commence_a_la_mesure_n() {
        // kit : 2 mesures, des coups seulement dans la 2e
        let mut p = kit_project();
        let k = p.tracks.iter().position(|t| t.is_kit()).unwrap();
        let kid = p.tracks[k].id;
        p.tracks[k].patterns[0].set_bars(2);
        p.tracks[k].patterns[0].notes = (0..4).map(|b| Note { start: BAR + b * PPQ, len: PPQ / 4, key: 0, vel: 1.0 }).collect();
        for s in p.scenes.iter_mut() {
            s.slots = vec![(kid, Some(0))];
            s.bars = Some(1);
            s.hold = true;
        }
        let a = render(&p, 64);
        for s in p.scenes.iter_mut() {
            s.start = 1;
        }
        let b = render(&p, 64);
        assert!(rms(&a) < 1e-6, "dès la mesure 1 : silence attendu ({})", rms(&a));
        assert!(rms(&b) > 1e-3, "dès la mesure 2 : les coups attendus");
    }

    #[test]
    fn bus_de_groupe() {
        let p = kit_project();
        let base = render(&p, 64);
        // toutes les pistes dans un bus vide : même son (à l'arrondi près)
        let mut q = p.clone();
        let bid = q.new_bus("Bus");
        let n = q.tracks.len() - 1;
        for t in q.tracks.iter_mut().take(n) {
            t.out = Some(bid);
        }
        let out = render(&q, 64);
        let diff = base.iter().zip(&out).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(diff < 1e-5, "bus vide : écart {diff}");
        assert!(rms(&out) > 1e-3);
        // bus muet : silence ; bus à -6 dB : moitié
        let mut m = q.clone();
        m.tracks[n].mute = true;
        assert!(rms(&render(&m, 64)) < 1e-6);
        let mut g = q.clone();
        g.tracks[n].vol_db = -6.0206;
        let r = rms(&render(&g, 64)) / rms(&out);
        assert!((r - 0.5).abs() < 0.01, "gain du bus : {r}");
        // effet sur le bus : le son change
        let mut fx = q.clone();
        fx.tracks[n].add_insert(FxType::TrackLp, &[("freq", 300.0)]);
        let d = out.iter().zip(&render(&fx, 64)).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(d > 1e-3, "effet du bus sans effet : {d}");
    }

    #[test]
    fn sidechain_a_cle() {
        let p = kit_project();
        let kit = p.tracks.iter().position(|t| t.is_kit()).unwrap();
        let bass = p.tracks.iter().position(|t| !t.is_kit()).unwrap();
        let kid = p.tracks[kit].id;
        let mut q = p.clone();
        let id = q.tracks[bass].add_insert(FxType::TrackScComp, &[("threshold", -40.0), ("ratio", 20.0)]);
        q.tracks[bass].inserts.iter_mut().find(|w| w.0.id == id).unwrap().0.key = Some(kid);
        // scène « Drop » : kick + basse
        let base = render_from(&p, 1, 64);
        let out = render_from(&q, 1, 64);
        assert!(out.iter().all(|x| x.is_finite()));
        assert!(rms(&out) < rms(&base) * 0.98, "pas de pompe : {} vs {}", rms(&out), rms(&base));
        // la source de la clé est rendue avant la piste qui l'écoute, quel que soit l'ordre
        let mut sw = q.clone();
        sw.tracks.swap(kit, bass);
        let out2 = render_from(&sw, 1, 64);
        let diff = out.iter().zip(&out2).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(diff < 1e-5, "ordre des pistes : écart {diff}");
    }

    #[test]
    fn effets_eteints_neutres_et_actifs() {
        let p = kit_project();
        let base = render(&p, 64);
        // allumés mais au neutre : rendu identique
        let mut q = p.clone();
        for t in q.tracks.iter_mut() {
            t.add_insert(FxType::TrackHp, &[("freq", 20.0)]);
            t.add_insert(FxType::TrackLp, &[("freq", 20000.0)]);
            t.add_insert(FxType::TrackEq, &[]);
        }
        assert_eq!(base, render(&q, 64));
        // un effet éteint ne change rien
        let mut q = p.clone();
        for t in q.tracks.iter_mut() {
            t.add_insert(FxType::TrackDist, &[("drive", 1.0)]);
            t.inserts[0].0.on = false;
        }
        assert_eq!(base, render(&q, 64));
        // chaque effet change le son (simples et Forge)
        let mut kinds: Vec<(FxType, Vec<(&str, f32)>)> = crate::params::TRACK_FX_SIMPLE.iter().map(|k| (*k, vec![])).collect();
        kinds[4].1 = vec![("low", 9.0)];
        for k in [FxType::Distortion, FxType::Reverb, FxType::Delay, FxType::Filter, FxType::Comp] {
            kinds.push((k, vec![]));
        }
        for (i, (k, vals)) in kinds.iter().enumerate() {
            let mut q = p.clone();
            for t in q.tracks.iter_mut() {
                t.add_insert(*k, vals);
            }
            let out = render(&q, 64);
            let diff = base.iter().zip(&out).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert!(diff > 1e-3, "effet {i} sans effet : {diff}");
            assert!(out.iter().all(|x| x.is_finite()), "effet {i} : NaN");
        }
    }

    #[test]
    fn automation_d_un_effet() {
        let p = kit_project();
        let mut q = p.clone();
        for t in q.tracks.iter_mut() {
            let id = t.add_insert(FxType::TrackLp, &[("freq", 20000.0)]);
            t.autos.push(AutoClip { name: String::new(), bars: 1, lanes: vec![AutoLane { target: AutoTarget::Insert(id, 0), values: vec![0.1; AUTO_STEPS_PER_BAR] }] });
            let id = t.id;
            for s in q.scenes.iter_mut() {
                s.set_auto(id, Some(0));
            }
        }
        let a = render(&p, 64);
        let b = render(&q, 64);
        let e = |v: &[f32]| v.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>();
        assert!(e(&b) < e(&a) * 0.7, "la lane passe-bas ne filtre pas : {} vs {}", e(&b), e(&a));
    }

    #[test]
    fn swing() {
        assert_eq!(swing_offset(0, 1.0, false), 0);
        assert_eq!(swing_offset(PPQ / 4, 1.0, false), PPQ / 12);
        assert_eq!(swing_offset(PPQ / 2, 1.0, false), 0);
    }

    #[test]
    fn fin_du_morceau() {
        let p = Project::demo();
        let sr = 48000.0;
        let mut e = engine_for(&p, sr);
        e.play(0, true);
        let len_s = e.song.song_len() as f64 / (p.bpm as f64 / 60.0 * PPQ as f64);
        let blocks = (len_s * sr as f64 / SUB as f64) as usize + 10;
        for _ in 0..blocks {
            e.render_block();
        }
        assert!(!e.is_playing());
    }

    #[test]
    fn clip_d_automation_par_scene() {
        let mut p = kit_project();
        p.tracks[1].mute = true;
        p.tracks[0].patterns[0].set_bars(1);
        p.scenes[0].bars = Some(2);
        p.scenes[0].repeats = 1;
        // clip de 2 mesures sous un pattern d'1 mesure : volume coupé la 1re mesure, plein la 2e
        let mut values = vec![0.0; AUTO_STEPS_PER_BAR];
        values.extend(vec![0.8; AUTO_STEPS_PER_BAR]);
        p.tracks[0].autos.push(AutoClip { name: String::new(), bars: 2, lanes: vec![AutoLane { target: AutoTarget::Volume, values }] });
        let id = p.tracks[0].id;
        p.scenes[0].set_auto(id, Some(0));
        p.scenes[1].set_auto(id, None);
        let sr = 48000.0;
        let bar_blocks = (sr as f64 * 60.0 / p.bpm as f64 * 4.0 / SUB as f64) as usize;
        let energy = |e: &mut Engine, blocks: usize| {
            let mut s = 0.0f64;
            for _ in 0..blocks {
                e.render_block();
                s += e.out_l.iter().map(|x| (*x as f64).powi(2)).sum::<f64>();
            }
            s
        };
        let mut e = engine_for(&p, sr);
        e.play(0, false);
        // on laisse 10 % de marge en fin de mesure (le volume est lissé)
        let skip = bar_blocks / 10;
        let _ = energy(&mut e, skip);
        let bar1 = energy(&mut e, bar_blocks - 2 * skip);
        let _ = energy(&mut e, 2 * skip);
        let bar2 = energy(&mut e, bar_blocks - 2 * skip);
        assert!(bar2 > 1e-3, "2e mesure muette");
        assert!(bar1 < bar2 * 1e-3, "le clip devrait couper la 1re mesure : {bar1} vs {bar2}");
        // scène 1 : pas de clip → volume de base
        let mut e = engine_for(&p, sr);
        e.play(1, false);
        let _ = energy(&mut e, skip);
        let s1 = energy(&mut e, bar_blocks - 2 * skip);
        assert!(s1 > bar2 * 0.3, "sans clip, la piste doit jouer : {s1} vs {bar2}");
    }

    #[test]
    fn scene_bouclee_et_zone_de_boucle() {
        let mut p = Project::demo();
        p.scenes[0].hold = true;
        let sr = 48000.0;
        let mut e = engine_for(&p, sr);
        e.play(0, true);
        let len_s = e.song.song_len() as f64 / (p.bpm as f64 / 60.0 * PPQ as f64);
        for _ in 0..((len_s * 2.0 * sr as f64 / SUB as f64) as usize) {
            e.render_block();
        }
        // la scène 0 tourne toujours, au-delà de la durée du morceau
        assert!(e.is_playing());
        assert_eq!(e.scene, 0);
        // zone de boucle : le temps reste dans [a, b)
        let (a, b) = (BAR, BAR + BAR / 4);
        e.handle(Cmd::SetLoop(Some((0, a, b))));
        assert!((e.tick - a as f64).abs() < 1e-6);
        for _ in 0..2000 {
            e.render_block();
            assert!(e.tick >= a as f64 - 1e-6 && e.tick < b as f64 + 1.0, "tick {}", e.tick);
        }
        // scène suivante demandée : la boucle cède
        e.handle(Cmd::QueueScene(1));
        for _ in 0..2000 {
            e.render_block();
        }
        assert_eq!(e.scene, 1);
    }
}
