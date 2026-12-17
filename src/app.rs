//! État de l'application, synchronisation interface → moteur audio, undo, MIDI, fichiers,
//! barre du haut et fenêtres (export, réglages, projets).

use crate::audio::{self, Audio};
use crate::dsp::patch::{Patch, PatchFile};
use crate::dsp::synth::PreparedPatch;
use crate::export::{self, ExportOptions, Range};
use crate::library::{self, LibItem, LibKind};
use crate::params::{FxType, ModSrc};
use crate::seq::engine::{make_track_synth, Cmd, Song, StereoSample};
use crate::seq::model::*;
use crate::ui::widgets::{self, ACCENT, DIM, MODC};
use crate::util;
use crate::wav::Depth;
use egui::{vec2, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ---------- undo générique par instantanés ----------

pub struct Undo<T> {
    past: Vec<T>,
    future: Vec<T>,
    committed: T,
}
impl<T: Clone + PartialEq> Undo<T> {
    pub fn new(v: &T) -> Self {
        Undo { past: Vec::new(), future: Vec::new(), committed: v.clone() }
    }
    /// À appeler chaque image : un geste (souris enfoncée) = une seule étape.
    pub fn track(&mut self, cur: &T, pointer_down: bool) {
        if !pointer_down && *cur != self.committed {
            self.past.push(std::mem::replace(&mut self.committed, cur.clone()));
            if self.past.len() > 200 {
                self.past.remove(0);
            }
            self.future.clear();
        }
    }
    pub fn undo(&mut self, cur: &mut T) -> bool {
        if *cur != self.committed {
            // modification en cours non validée : on revient à l'état validé
            *cur = self.committed.clone();
            return true;
        }
        if let Some(prev) = self.past.pop() {
            self.future.push(std::mem::replace(&mut self.committed, prev.clone()));
            *cur = prev;
            return true;
        }
        false
    }
    pub fn redo(&mut self, cur: &mut T) -> bool {
        if let Some(next) = self.future.pop() {
            self.past.push(std::mem::replace(&mut self.committed, next.clone()));
            *cur = next;
            return true;
        }
        false
    }
    pub fn reset(&mut self, v: &T) {
        self.past.clear();
        self.future.clear();
        self.committed = v.clone();
    }
}

// ---------- réglages persistants ----------

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub device: Option<String>,
    pub buffer: Option<u32>,
    pub midi_port: Option<String>,
    pub last_project: Option<String>,
    /// Grid : rails repliés (pistes, réglages de l'éditeur)
    pub tracks_folded: bool,
    pub editor_folded: bool,
    /// largeur d'une touche du piano roll (0 = défaut)
    pub key_w: f32,
    /// mode live : en lecture, une scène demandée part à la fin de la scène en cours (sinon tout de suite)
    pub scene_queue: bool,
    /// qualité du rendu en direct : Économe (sinon Maximale) ; l'export est toujours au maximum
    pub live_eco: bool,
    /// Forge : tous les réglages (sinon le mode Simple)
    pub forge_expert: bool,
    /// bibliothèque : Essentiels (défaut), Favoris ou Tout
    pub lib_view: crate::library::LibView,
}
impl Settings {
    fn path() -> PathBuf {
        util::data_dir().join("settings.json")
    }
    pub fn load() -> Settings {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = util::write_atomic(&Self::path(), s.as_bytes());
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Forge,
    Grid,
    Library,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bottom {
    Env(usize),
    Lfo(usize),
    Matrix,
    Fx,
    Voice,
}

pub struct LibSaveDialog {
    pub name: String,
    pub category: String,
    pub kind: LibKind,
    pub note: u8,
    pub vel: f32,
    pub hold_ms: f32,
    pub normalize: bool,
}

pub struct ExportDialog {
    pub scene_mode: bool,
    pub scene: usize,
    pub passes: u32,
    pub sr: u32,
    pub depth: Depth,
    pub tail: bool,
    pub normalize: bool,
    pub stems: bool,
    pub stems_bus: bool,
    pub name: String,
}

pub struct ExportJob {
    pub progress: Arc<AtomicU32>,
    pub cancel: Arc<AtomicBool>,
    pub result: Arc<Mutex<Option<Result<export::ExportReport, String>>>>,
}

/// Geste en cours dans le piano roll ou la grille de pads (origine en ticks / rangées).
#[derive(Clone, Copy, PartialEq)]
pub enum RollDrag {
    None,
    Move { tick: i64, row: i32 },
    Resize { tick: i64 },
    Marquee { from: egui::Pos2, add: bool },
}

/// Zone qui reçoit Suppr, Ctrl+D, F2 et les flèches (dernier clic).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tracks,
    Scenes,
    Notes,
    Library,
}

/// Ce qu'on glisse d'un panneau à l'autre.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DragItem {
    Track(usize),
    Scene(usize),
    Lib(usize),
}


pub struct App {
    pub audio: Option<Audio>,
    pub audio_err: Option<String>,
    /// Sortie perdue : dernière tentative de reconnexion.
    audio_retry: Option<Instant>,
    pub settings: Settings,
    pub tab: Tab,
    pub status: String,
    pub status_t: Instant,

    // Forge
    pub patch: Patch,
    pub patch_sent: Option<Patch>,
    pub patch_undo: Undo<Patch>,
    /// Forge, mode Simple : instantané de base + position des 6 boutons
    pub simple: Option<crate::simple::Simple>,
    pub forge_target: Option<u32>,
    pub bottom: Bottom,
    pub octave: i32,
    pub held: Vec<u8>,
    pub lib_save: Option<LibSaveDialog>,
    pub xfer_tables: Option<Vec<PathBuf>>,
    pub table_filter: String,
    pub mw: f32,
    pub pb: f32,
    pub sel_fx: usize,

    // Grid
    pub project: Project,
    pub project_dir: Option<PathBuf>,
    pub project_sent: Option<Project>,
    pub project_undo: Undo<Project>,
    pub attached: HashMap<u32, (String, Vec<(u32, FxType)>)>,
    pub samples: HashMap<String, Arc<StereoSample>>,
    pub sel_track: usize,
    pub sel_pattern: usize,
    pub sel_pad: usize,
    pub grid_div: i64,
    pub triplet: bool,
    pub song_mode: bool,
    pub record: bool,
    pub quantize: bool,
    pub fold: bool,
    pub roll_drag: RollDrag,
    pub roll_scroll_key: i32,
    pub auto_target: AutoTarget,
    pub new_vel: f32,
    pub master_sig: Vec<(u32, FxType)>,
    /// structure de la chaîne d'effets envoyée au moteur, par piste
    pub rack_sigs: HashMap<u32, Vec<(u32, FxType)>>,
    pub focus: Focus,
    /// notes sélectionnées (indices dans le pattern affiché `sel_of` = (id piste, pattern))
    pub sel_notes: Vec<usize>,
    pub sel_of: (u32, usize),
    /// notes sélectionnées au début du geste en cours
    pub drag_orig: Vec<(usize, Note)>,
    pub drag_key: Option<u8>,
    /// position (tick) du dernier clic droit dans l'éditeur, pour « Coller ici »
    pub ctx_tick: i64,
    pub clip_notes: Vec<Note>,
    pub clip_pattern: Option<Pattern>,
    pub sel_scene: usize,
    pub rename_track: Option<(usize, String)>,
    pub rename_scene: Option<usize>,
    /// panneau 📚 SONS déplié
    pub sounds_open: bool,
    /// boucle d'édition : (scène, début, fin) en ticks
    pub loop_region: Option<(usize, i64, i64)>,
    /// clip d'automation affiché dans l'éditeur, et mode « dessiner l'automation sur la grille »
    pub sel_auto: usize,
    /// effet sélectionné dans la chaîne de la piste
    pub sel_insert: usize,
    pub auto_draw: bool,
    /// zone de temps sélectionnée dans la gouttière des mesures (ticks du pattern)
    pub time_sel: Option<(i64, i64)>,
    /// éditeur vertical : zoom, tick en haut, suivi de la lecture
    /// 1 = pattern entier visible
    pub zoom: f32,
    pub time_scroll: f32,
    pub follow: bool,
    /// scène dont le nom est en cours d'édition
    pub scene_edit: Option<usize>,
    pub snd_filter: String,
    /// aide de la zone survolée (affichée dans la barre d'état à l'image suivante)
    pub hint: &'static str,
    pub hint_next: &'static str,

    // Bibliothèque
    pub lib: Vec<LibItem>,
    pub lib_filter: String,
    pub lib_cat: Option<String>,
    /// étiquettes cochées (toutes requises)
    pub lib_tags: Vec<String>,
    pub lib_rename: Option<(usize, String)>,
    pub lib_sel: Option<usize>,
    /// sons mis à la corbeille : (dossier d'origine, dossier dans la corbeille)
    pub lib_trash: Vec<(PathBuf, PathBuf)>,

    // Fenêtres
    pub export_dlg: Option<ExportDialog>,
    pub export_job: Option<ExportJob>,
    pub export_msg: Option<String>,
    pub show_settings: bool,
    pub show_projects: bool,
    pub save_as: Option<String>,
    pub confirm_new: bool,

    pub midi: Option<midir::MidiInputConnection<()>>,
    pub midi_target: Arc<AtomicU32>, // 0 = Forge, sinon id de piste
    pub midi_ports: Vec<String>,
    pub last_autosave: Instant,
    pub peaks: Vec<f32>,
}

pub const SHORTCUTS: &str = "Raccourcis : Espace = lecture · Ctrl+Z / Ctrl+Y = annuler / rétablir · Suppr = supprimer · Ctrl+D = dupliquer · Ctrl+C / X / V = copier / couper / coller · Ctrl+A = tout sélectionner · F2 = renommer · flèches = déplacer (Maj : plus loin) · Échap = désélectionner · Ctrl+1 / 2 / 3 = onglets · Ctrl+S = enregistrer";

pub const KEYMAP: [(egui::Key, i32); 17] = [
    (egui::Key::A, 0), (egui::Key::W, 1), (egui::Key::S, 2), (egui::Key::E, 3), (egui::Key::D, 4), (egui::Key::F, 5),
    (egui::Key::T, 6), (egui::Key::G, 7), (egui::Key::Y, 8), (egui::Key::H, 9), (egui::Key::U, 10), (egui::Key::J, 11),
    (egui::Key::K, 12), (egui::Key::O, 13), (egui::Key::L, 14), (egui::Key::P, 15), (egui::Key::Semicolon, 16),
];

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> App {
        widgets::apply_theme(&cc.egui_ctx);
        util::ensure_dirs();
        library::ensure_factory();
        let settings = Settings::load();
        let lib = library::list();
        let mut project = settings
            .last_project
            .as_ref()
            .and_then(|p| Project::load(Path::new(p)).ok())
            .unwrap_or_else(|| demo_with_library(&lib));
        if project.tracks.is_empty() && project.name == "Nouveau projet" {
            project = demo_with_library(&lib);
        }
        let project_dir = settings.last_project.as_ref().map(PathBuf::from).filter(|p| p.join("project.json").exists() && !p.ends_with("_autosave"));
        let patch = crate::dsp::patch::factory_presets().into_iter().nth(2).unwrap_or_default();
        let mut app = App {
            audio: None,
            audio_err: None,
            audio_retry: None,
            settings,
            tab: Tab::Grid,
            status: String::new(),
            status_t: Instant::now(),
            patch_undo: Undo::new(&patch),
            simple: None,
            patch,
            patch_sent: None,
            forge_target: None,
            bottom: Bottom::Env(0),
            octave: 4,
            held: Vec::new(),
            lib_save: None,
            xfer_tables: None,
            table_filter: String::new(),
            mw: 0.0,
            pb: 0.0,
            sel_fx: 0,
            project_undo: Undo::new(&project),
            project,
            project_dir,
            project_sent: None,
            attached: HashMap::new(),
            samples: HashMap::new(),
            sel_track: 0,
            sel_pattern: 0,
            sel_pad: 0,
            grid_div: 16,
            triplet: false,
            song_mode: true,
            record: false,
            quantize: true,
            fold: false,
            roll_drag: RollDrag::None,
            roll_scroll_key: -1,
            auto_target: AutoTarget::Volume,
            new_vel: 0.8,
            master_sig: Vec::new(),
            rack_sigs: HashMap::new(),
            focus: Focus::Notes,
            sel_notes: Vec::new(),
            sel_of: (0, 0),
            drag_orig: Vec::new(),
            drag_key: None,
            ctx_tick: 0,
            clip_notes: Vec::new(),
            clip_pattern: None,
            sel_scene: 0,
            rename_track: None,
            rename_scene: None,
            sounds_open: false,
            loop_region: None,
            sel_auto: 0,
            sel_insert: 0,
            auto_draw: false,
            time_sel: None,
            zoom: 1.0,
            time_scroll: 0.0,
            follow: true,
            scene_edit: None,
            snd_filter: String::new(),
            hint: "",
            hint_next: "",
            lib,
            lib_filter: String::new(),
            lib_cat: None,
            lib_tags: Vec::new(),
            lib_rename: None,
            lib_sel: None,
            lib_trash: Vec::new(),
            export_dlg: None,
            export_job: None,
            export_msg: None,
            show_settings: false,
            show_projects: false,
            save_as: None,
            confirm_new: false,
            midi: None,
            midi_target: Arc::new(AtomicU32::new(0)),
            midi_ports: Vec::new(),
            last_autosave: Instant::now(),
            peaks: vec![0.0; MAX_TRACKS + 2],
        };
        app.start_audio();
        app.connect_midi(app.settings.midi_port.clone());
        // vérification visuelle : ACAFLY_TAB=forge|grid|lib, ACAFLY_TRACK=n
        match std::env::var("ACAFLY_TAB").as_deref() {
            Ok("forge") => app.tab = Tab::Forge,
            Ok("grid") => app.tab = Tab::Grid,
            Ok("lib") => app.tab = Tab::Library,
            _ => {}
        }
        if let Some(n) = std::env::var("ACAFLY_TRACK").ok().and_then(|s| s.parse().ok()) {
            app.sel_track = n;
        }
        app
    }

    pub fn sr(&self) -> f32 {
        self.audio.as_ref().map(|a| a.sr).unwrap_or(48000.0)
    }
    pub fn send(&self, c: Cmd) {
        if let Some(a) = &self.audio {
            let _ = a.tx.try_send(c);
        }
    }
    pub fn toast(&mut self, s: impl Into<String>) {
        self.status = s.into();
        self.status_t = Instant::now();
    }

    pub fn start_audio(&mut self) {
        self.audio = None;
        let song = Arc::new(self.build_song());
        match audio::start(song, self.settings.device.as_deref(), self.settings.buffer) {
            Ok(a) => {
                self.audio = Some(a);
                self.audio_err = None;
                // tout renvoyer au nouveau moteur
                self.attached.clear();
                self.rack_sigs.clear();
                self.project_sent = None;
                self.patch_sent = None;
                self.master_sig = vec![(u32::MAX, FxType::Utility)];
                let sr = self.sr();
                let s = Box::new(crate::dsp::synth::Synth::new(sr, PreparedPatch::new(self.patch.clone(), sr, true)));
                self.send(Cmd::ForgeSynth(s));
                self.send(Cmd::SetLiveEco(self.settings.live_eco));
                self.patch_sent = Some(self.patch.clone());
            }
            Err(e) => {
                util::log(&format!("audio : {e}"));
                self.audio_err = Some(e);
            }
        }
    }

    /// Sortie débranchée : rouvrir le périphérique choisi ou, à défaut, la sortie par défaut.
    fn watch_audio(&mut self) {
        if self.audio.as_ref().is_some_and(|a| a.lost.load(Ordering::Relaxed)) {
            self.audio = None;
            self.audio_retry = Some(Instant::now() - std::time::Duration::from_secs(2));
        }
        let Some(t) = self.audio_retry else { return };
        if t.elapsed().as_secs() < 2 {
            return;
        }
        self.start_audio();
        match &self.audio {
            Some(a) => {
                self.audio_retry = None;
                let msg = format!("Sortie audio perdue, reconnecté sur « {} »", a.device);
                util::log(&msg);
                self.toast(msg);
            }
            None => self.audio_retry = Some(Instant::now()),
        }
    }

    pub fn connect_midi(&mut self, port: Option<String>) {
        self.midi = None;
        let Ok(input) = midir::MidiInput::new("acaFly Studio") else { return };
        let ports = input.ports();
        self.midi_ports = ports.iter().filter_map(|p| input.port_name(p).ok()).collect();
        let chosen = match &port {
            Some(name) => ports.iter().find(|p| input.port_name(p).ok().as_deref() == Some(name.as_str())).cloned(),
            None => ports.first().cloned(),
        };
        let Some(p) = chosen else { return };
        let name = input.port_name(&p).unwrap_or_default();
        let Some(tx) = self.audio.as_ref().map(|a| a.tx.clone()) else { return };
        let target = self.midi_target.clone();
        let mut mw = 0.0f32;
        let mut pb = 0.0f32;
        let conn = input.connect(
            &p,
            "acafly-in",
            move |_, msg, _| {
                if msg.is_empty() {
                    return;
                }
                let st = msg[0] & 0xF0;
                let tgt = target.load(Ordering::Relaxed);
                let note = |key: u8, vel: f32, on: bool| if tgt == 0 { Cmd::ForgeNote { key, vel, on } } else { Cmd::TrackNote { id: tgt, key, vel, on } };
                match (st, msg.len()) {
                    (0x90, 3) if msg[2] > 0 => { let _ = tx.try_send(note(msg[1], msg[2] as f32 / 127.0, true)); }
                    (0x80, 3) | (0x90, 3) => { let _ = tx.try_send(note(msg[1], 0.0, false)); }
                    (0xB0, 3) if msg[1] == 1 => { mw = msg[2] as f32 / 127.0; let _ = tx.try_send(Cmd::ForgeCtl { mw, pb, at: 0.0 }); }
                    (0xE0, 3) => {
                        let v = ((msg[2] as i32) << 7 | msg[1] as i32) - 8192;
                        pb = v as f32 / 8192.0;
                        let _ = tx.try_send(Cmd::ForgeCtl { mw, pb, at: 0.0 });
                    }
                    _ => {}
                }
            },
            (),
        );
        match conn {
            Ok(c) => {
                self.midi = Some(c);
                self.settings.midi_port = Some(name.clone());
                self.toast(format!("MIDI : {name}"));
            }
            Err(e) => util::log(&format!("MIDI : {e}")),
        }
    }

    pub fn load_sample_cached(samples: &mut HashMap<String, Arc<StereoSample>>, p: &str) -> Option<Arc<StereoSample>> {
        if let Some(s) = samples.get(p) {
            return Some(s.clone());
        }
        match StereoSample::load(Path::new(p)) {
            Ok(s) => {
                let s = Arc::new(s);
                samples.insert(p.to_string(), s.clone());
                Some(s)
            }
            Err(e) => {
                util::log(&format!("sample : {e}"));
                None
            }
        }
    }

    pub fn build_song(&mut self) -> Song {
        let samples = &mut self.samples;
        Song::build(&self.project, &mut |p: &str| App::load_sample_cached(samples, p))
    }

    /// Envoie au moteur ce qui a changé depuis la dernière image.
    pub fn sync(&mut self) {
        if self.audio.is_none() {
            return;
        }
        let sr = self.sr();
        // Forge → instrument de la piste éditée
        if let Some(id) = self.forge_target {
            let file = self.patch.to_file();
            if let Some(t) = self.project.tracks.iter_mut().find(|t| t.id == id) {
                if let TrackKind::Synth { preset, .. } = &mut t.kind {
                    let w = PatchFileWrap(file);
                    if **preset != w {
                        **preset = w;
                    }
                }
            } else {
                self.forge_target = None;
            }
        }
        // Forge (aperçu)
        if self.patch_sent.as_ref() != Some(&self.patch) {
            let rebuild = self.patch_sent.as_ref().map(|p| p.fx_signature() != self.patch.fx_signature()).unwrap_or(true);
            self.send(Cmd::ForgePatch(PreparedPatch::new(self.patch.clone(), sr, rebuild)));
            self.patch_sent = Some(self.patch.clone());
        }
        // Projet
        if self.project_sent.as_ref() != Some(&self.project) {
            let song = Arc::new(self.build_song());
            self.send(Cmd::SetSong(song));
            // synthés de pistes
            let mut seen = Vec::new();
            for t in &self.project.tracks {
                if let TrackKind::Synth { preset, .. } = &t.kind {
                    seen.push(t.id);
                    let json = serde_json::to_string(&preset.0).unwrap_or_default();
                    let prev = self.attached.get(&t.id).cloned();
                    if prev.as_ref().map(|p| &p.0) == Some(&json) {
                        continue;
                    }
                    let (patch, _) = Patch::from_file(&preset.0, None);
                    let sig = patch.fx_signature();
                    match prev {
                        None => {
                            let mut s = make_track_synth(&patch, sr);
                            s.set_bpm(self.project.bpm);
                            self.send(Cmd::AttachSynth(t.id, s));
                        }
                        Some((_, old_sig)) => {
                            self.send(Cmd::SetTrackPatch(t.id, PreparedPatch::new(patch, sr, old_sig != sig)));
                        }
                    }
                    self.attached.insert(t.id, (json, sig));
                }
            }
            self.attached.retain(|id, _| seen.contains(id));
            // chaînes d'effets des pistes : reconstruites quand leur structure change
            for t in &self.project.tracks {
                let sig: Vec<(u32, FxType)> = t.inserts.iter().map(|w| (w.0.id, w.0.kind)).collect();
                if self.rack_sigs.get(&t.id) != Some(&sig) {
                    let slots = crate::seq::engine::fx_slots(&t.inserts);
                    self.send(Cmd::SetTrackRack(t.id, crate::dsp::fx::FxRack::new(&slots, sr)));
                    self.rack_sigs.insert(t.id, sig);
                }
            }
            let ids: Vec<u32> = self.project.tracks.iter().map(|t| t.id).collect();
            self.rack_sigs.retain(|id, _| ids.contains(id));
            // rack master
            let sig: Vec<(u32, FxType)> = self.project.master_fx.iter().map(|f| (f.0.id, f.0.kind)).collect();
            if sig != self.master_sig {
                let slots: Vec<_> = self
                    .project
                    .master_fx
                    .iter()
                    .map(|w| {
                        let mut s = crate::dsp::patch::FxSlot::new(w.0.kind, w.0.id);
                        s.on = w.0.on;
                        for (k, v) in &w.0.p {
                            if let Some(j) = w.0.kind.params().iter().position(|d| &d.id == k) {
                                s.p[j] = *v;
                            }
                        }
                        s
                    })
                    .collect();
                self.send(Cmd::SetMasterRack(crate::dsp::fx::FxRack::new(&slots, sr)));
                self.master_sig = sig;
            }
            self.project_sent = Some(self.project.clone());
        }
        // cible MIDI
        let tgt = if self.tab == Tab::Grid { self.project.tracks.get(self.sel_track).map(|t| t.id).unwrap_or(0) } else { 0 };
        self.midi_target.store(tgt, Ordering::Relaxed);
    }

    fn drain_audio(&mut self) {
        let Some(a) = &self.audio else { return };
        while a.garbage.try_recv().is_ok() {}
        let mut recs = Vec::new();
        while let Ok(r) = a.rec.try_recv() {
            recs.push(r);
        }
        for i in 0..self.peaks.len() {
            let v = a.shared.take_peak(i);
            self.peaks[i] = (self.peaks[i] * 0.85).max(v);
        }
        let unit = self.grid_unit();
        if !recs.is_empty() {
            // l'enregistrement trie les notes : les indices sélectionnés ne valent plus
            self.sel_notes.clear();
        }
        for r in recs {
            if let Some(t) = self.project.tracks.iter_mut().find(|t| t.id == r.track) {
                let kit = t.is_kit();
                if let Some(p) = t.patterns.get_mut(r.pattern) {
                    let (start, len) = if self.quantize {
                        let s = ((r.start as f64 / unit as f64).round() as i64 * unit).rem_euclid(p.len_ticks());
                        (s, ((r.len as f64 / unit as f64).round() as i64 * unit).max(unit))
                    } else {
                        (r.start, r.len)
                    };
                    let key = if kit { r.key.saturating_sub(36).min(PADS as u8 - 1) } else { r.key };
                    p.notes.retain(|n| !(n.start == start && n.key == key));
                    p.notes.push(Note { start, len, key, vel: r.vel });
                    p.sort();
                }
            }
        }
    }

    pub fn grid_unit(&self) -> i64 {
        let u = BAR / self.grid_div.max(1);
        if self.triplet { u * 2 / 3 } else { u }
    }

    // ---------- clavier de l'ordinateur ----------
    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        let ctrl = ctx.input(|i| i.modifiers.command);
        for ev in events {
            // Ctrl+C / X / V arrivent sous forme d'événements presse-papiers, pas de touches
            match &ev {
                egui::Event::Copy => self.copy_notes(ctx, false),
                egui::Event::Cut => self.copy_notes(ctx, true),
                egui::Event::Paste(text) => self.paste_text(text),
                _ => {}
            }
            if let egui::Event::Key { key, physical_key, pressed, repeat, modifiers, .. } = ev {
                let pk = physical_key.unwrap_or(key);
                // touches d'édition (répétition autorisée pour les flèches)
                if pressed && !modifiers.command {
                    let step = if modifiers.shift { 4 } else { 1 };
                    // éditeur vertical : haut/bas = temps, gauche/droite = pad ou hauteur ; scènes : gauche/droite
                    let notes = self.focus == Focus::Notes;
                    let kit = self.project.tracks.get(self.sel_track).map(|t| t.is_kit()).unwrap_or(false);
                    // rows_of : pads croissants, notes décroissantes
                    let side = |dir: i32| if kit { dir } else { -dir * if modifiers.shift { 12 } else { 1 } };
                    let handled = match key {
                        egui::Key::ArrowUp if notes => self.arrow(-step, 0),
                        egui::Key::ArrowDown if notes => self.arrow(step, 0),
                        egui::Key::ArrowLeft if notes => self.arrow(0, side(-1)),
                        egui::Key::ArrowRight if notes => self.arrow(0, side(1)),
                        egui::Key::ArrowUp if self.focus == Focus::Tracks => self.arrow(0, -1),
                        egui::Key::ArrowDown if self.focus == Focus::Tracks => self.arrow(0, 1),
                        egui::Key::ArrowLeft if self.focus == Focus::Scenes => self.arrow(0, -1),
                        egui::Key::ArrowRight if self.focus == Focus::Scenes => self.arrow(0, 1),
                        _ => false,
                    };
                    if handled {
                        continue;
                    }
                }
                if repeat {
                    continue;
                }
                if pressed && modifiers.command {
                    match key {
                        egui::Key::Z if modifiers.shift => self.redo(),
                        egui::Key::Z => self.undo(),
                        egui::Key::Y => self.redo(),
                        egui::Key::S => self.save_project(),
                        egui::Key::D => self.duplicate_focused(),
                        egui::Key::A => self.select_all_notes(),
                        _ => match pk {
                            // touches physiques : sur AZERTY, Ctrl+1 donne « & »
                            egui::Key::Num1 => self.tab = Tab::Forge,
                            egui::Key::Num2 => self.tab = Tab::Grid,
                            egui::Key::Num3 => self.tab = Tab::Library,
                            _ => {}
                        },
                    }
                    continue;
                }
                if ctrl {
                    continue;
                }
                if pressed {
                    match key {
                        egui::Key::Space => self.toggle_play(),
                        egui::Key::Delete | egui::Key::Backspace => self.delete_focused(),
                        egui::Key::F2 => self.rename_focused(),
                        egui::Key::Escape => self.escape(),
                        egui::Key::Enter if self.focus == Focus::Scenes && self.tab == Tab::Grid => self.play_scene(self.sel_scene),
                        egui::Key::PageUp => self.step_scene(-1),
                        egui::Key::PageDown => self.step_scene(1),
                        _ => {}
                    }
                    if matches!(key, egui::Key::Space | egui::Key::Delete | egui::Key::Backspace | egui::Key::F2 | egui::Key::Escape | egui::Key::Enter | egui::Key::PageUp | egui::Key::PageDown) {
                        continue;
                    }
                }
                if pressed && pk == egui::Key::Z {
                    self.octave = (self.octave - 1).max(0);
                    continue;
                }
                if pressed && pk == egui::Key::X {
                    self.octave = (self.octave + 1).min(8);
                    continue;
                }
                if let Some((_, semi)) = KEYMAP.iter().find(|(k, _)| *k == pk) {
                    let note = ((self.octave + 1) * 12 + semi).clamp(0, 127) as u8;
                    self.play_note(note, pressed, 0.85);
                }
            }
        }
    }

    pub fn play_note(&mut self, note: u8, on: bool, vel: f32) {
        if on {
            if !self.held.contains(&note) {
                self.held.push(note);
            }
        } else {
            self.held.retain(|&n| n != note);
        }
        match self.tab {
            Tab::Grid => {
                if let Some(t) = self.project.tracks.get(self.sel_track) {
                    // sur un kit, la rangée du clavier joue les 8 pads (C… = pad 1)
                    let key = if t.is_kit() { (note as i32 - (self.octave + 1) * 12).clamp(0, PADS as i32 - 1) as u8 } else { note };
                    self.send(Cmd::TrackNote { id: t.id, key, vel, on });
                }
            }
            _ => self.send(Cmd::ForgeNote { key: note, vel, on }),
        }
    }

    pub fn toggle_play(&mut self) {
        let playing = self.audio.as_ref().map(|a| a.shared.playing.load(Ordering::Relaxed)).unwrap_or(false);
        if playing {
            self.send(Cmd::Stop);
        } else {
            let scene = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
            self.send(Cmd::Play { scene, song_mode: self.song_mode });
        }
    }

    /// Scène précédente / suivante (tout de suite, ou à la fin de la scène en mode live).
    pub fn step_scene(&mut self, d: i32) {
        let n = self.project.scenes.len();
        if n == 0 {
            return;
        }
        let a = self.audio.as_ref().map(|a| &a.shared);
        let cur = a.map(|s| s.queued.load(Ordering::Relaxed)).filter(|&q| q != usize::MAX).or_else(|| a.map(|s| s.scene.load(Ordering::Relaxed))).unwrap_or(self.sel_scene);
        let to = (cur as i32 + d).clamp(0, n as i32 - 1) as usize;
        self.sel_scene = to;
        // la boucle d'édition retient la lecture : on la lâche pour changer de scène
        if self.loop_region.is_some_and(|l| l.0 != to) {
            self.set_loop(None);
        }
        self.play_scene(to);
    }

    pub fn set_loop(&mut self, l: Option<(usize, i64, i64)>) {
        self.loop_region = l;
        self.send(Cmd::SetLoop(l));
    }

    pub fn is_playing(&self) -> bool {
        self.audio.as_ref().map(|a| a.shared.playing.load(Ordering::Relaxed)).unwrap_or(false)
    }

    pub fn undo(&mut self) {
        if self.tab == Tab::Library && !self.lib_trash.is_empty() {
            self.lib_restore();
            return;
        }
        self.sel_notes.clear();
        self.roll_drag = RollDrag::None;
        let ok = match self.tab {
            Tab::Forge => self.patch_undo.undo(&mut self.patch),
            _ => self.project_undo.undo(&mut self.project),
        };
        if ok {
            self.toast("Annulé");
        }
    }
    pub fn redo(&mut self) {
        self.sel_notes.clear();
        self.roll_drag = RollDrag::None;
        let ok = match self.tab {
            Tab::Forge => self.patch_undo.redo(&mut self.patch),
            _ => self.project_undo.redo(&mut self.project),
        };
        if ok {
            self.toast("Rétabli");
        }
    }

    // ---------- projets ----------
    pub fn save_project(&mut self) {
        match self.project_dir.clone() {
            Some(d) => self.save_project_to(&d),
            None => self.save_as = Some(self.project.name.clone()),
        }
    }
    pub fn save_project_to(&mut self, dir: &Path) {
        match self.project.save(dir) {
            Ok(()) => {
                self.project_dir = Some(dir.to_path_buf());
                self.settings.last_project = Some(dir.to_string_lossy().to_string());
                self.settings.save();
                self.toast(format!("Projet enregistré : {}", dir.display()));
            }
            Err(e) => self.toast(format!("Erreur d'enregistrement : {e}")),
        }
    }
    pub fn open_project(&mut self, dir: &Path) {
        match Project::load(dir) {
            Ok(p) => {
                self.project = p;
                self.project_undo.reset(&self.project);
                self.project_dir = Some(dir.to_path_buf());
                self.settings.last_project = Some(dir.to_string_lossy().to_string());
                self.settings.save();
                self.sel_track = 0;
                self.sel_pattern = 0;
                self.forge_target = None;
                self.send(Cmd::Stop);
                self.toast(format!("Projet ouvert : {}", self.project.name));
            }
            Err(e) => self.toast(format!("Ouverture impossible : {e}")),
        }
    }
    fn autosave(&mut self) {
        if self.last_autosave.elapsed().as_secs() < 120 {
            return;
        }
        self.last_autosave = Instant::now();
        let dir = self.project_dir.clone().unwrap_or_else(|| util::projects_dir().join("_autosave"));
        if let Err(e) = self.project.save(&dir) {
            util::log(&format!("autosave : {e}"));
        }
    }

    // ---------- barre du haut ----------
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("acaFly").strong().size(18.0).color(ACCENT));
            ui.add_space(6.0);
            // toujours visible, même fenêtre étroite
            if ui.button("⚙ Audio").on_hover_text("Sortie audio (casque, enceintes…) et MIDI").clicked() {
                self.show_settings = true;
            }
            for (t, name) in [(Tab::Forge, "🎹 Forge"), (Tab::Grid, "🎵 Grid"), (Tab::Library, "📚 Bibliothèque")] {
                if ui.selectable_label(self.tab == t, RichText::new(name).size(14.0)).clicked() {
                    self.tab = t;
                }
            }
            ui.separator();
            let playing = self.is_playing();
            if ui.add(egui::Button::new(RichText::new(if playing { "⏹" } else { "▶" }).size(16.0)).min_size(vec2(32.0, 24.0))).on_hover_text("Lecture / stop (Espace)").clicked() {
                self.toggle_play();
            }
            let rec_col = if self.record { Color32::from_rgb(255, 80, 80) } else { DIM };
            if ui.add(egui::Button::new(RichText::new("⏺").size(16.0).color(rec_col)).min_size(vec2(28.0, 24.0))).on_hover_text("Enregistrement live dans la piste sélectionnée").clicked() {
                self.record = !self.record;
                let id = if self.record { self.project.tracks.get(self.sel_track).map(|t| t.id) } else { None };
                self.send(Cmd::SetRecord(id));
            }
            if ui.selectable_label(self.song_mode, "Morceau").on_hover_text("Enchaîne les scènes dans l'ordre").clicked() {
                self.song_mode = true;
                self.send(Cmd::SetSongMode(true));
            }
            if ui.selectable_label(!self.song_mode, "Boucle").on_hover_text("Boucle la scène en cours").clicked() {
                self.song_mode = false;
                self.send(Cmd::SetSongMode(false));
            }
            if ui.add(egui::Button::new("⏮").min_size(vec2(26.0, 24.0))).on_hover_text("Scène précédente (Page préc.) · tout de suite, ou à la fin de la scène en mode live (réglages)").clicked() {
                self.step_scene(-1);
            }
            if ui.add(egui::Button::new("⏭").min_size(vec2(26.0, 24.0))).on_hover_text("Scène suivante (Page suiv.)").clicked() {
                self.step_scene(1);
            }
            if let Some((_, a, b)) = self.loop_region {
                let txt = format!("🔁 {} → {}", util::tick_label(a), util::tick_label(b));
                if ui.add(egui::Button::new(RichText::new(txt).color(MODC))).on_hover_text("Boucle d'édition active · clic : l'arrêter (Échap)").clicked() {
                    self.set_loop(None);
                }
            }
            ui.separator();
            ui.label("BPM");
            ui.add(egui::DragValue::new(&mut self.project.bpm).range(40.0..=240.0).speed(0.2).fixed_decimals(1));
            ui.label("Swing");
            let mut sw = self.project.swing * 100.0;
            if ui.add(egui::DragValue::new(&mut sw).range(0.0..=100.0).speed(0.5).suffix(" %")).changed() {
                self.project.swing = sw / 100.0;
            }
            ui.checkbox(&mut self.project.swing8, "1/8").on_hover_text("Swing sur les croches (sinon doubles-croches)");
            egui::ComboBox::from_id_salt("key").width(44.0).selected_text(KEYS[self.project.key as usize % 12]).show_ui(ui, |ui| {
                for (i, k) in KEYS.iter().enumerate() {
                    ui.selectable_value(&mut self.project.key, i as u8, *k);
                }
            });
            egui::ComboBox::from_id_salt("scale").width(110.0).selected_text(SCALES[self.project.scale.min(SCALES.len() - 1)].0).show_ui(ui, |ui| {
                for (i, s) in SCALES.iter().enumerate() {
                    ui.selectable_value(&mut self.project.scale, i, s.0);
                }
            });
            ui.toggle_value(&mut self.project.metronome, "🔔").on_hover_text("Métronome");
            ui.separator();
            if ui.button("📂 Projets").on_hover_text("Ouvrir, créer ou enregistrer un projet").clicked() {
                self.show_projects = true;
            }
            if ui.button("⟲").on_hover_text("Annuler (Ctrl+Z)").clicked() {
                self.undo();
            }
            if ui.button("⟳").on_hover_text("Rétablir (Ctrl+Y)").clicked() {
                self.redo();
            }
            if ui.button("💾").on_hover_text("Enregistrer (Ctrl+S)").clicked() {
                self.save_project();
            }
            if ui.button("⬇ WAV").on_hover_text("Exporter en WAV").clicked() {
                self.open_export_dialog();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    widgets::meter(ui, self.peaks[MAX_TRACKS], 60.0, 5.0);
                    widgets::meter(ui, self.peaks[MAX_TRACKS + 1], 60.0, 5.0);
                });
            });
        });
    }

    pub fn open_export_dialog(&mut self) {
        let scene = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        self.export_dlg = Some(ExportDialog {
            scene_mode: false,
            scene,
            passes: 1,
            sr: 44100,
            depth: Depth::I24,
            tail: true,
            normalize: false,
            stems: false,
            stems_bus: false,
            name: format!("{} - {}", util::safe_name(&self.project.name), util::now_stamp()),
        });
    }

    fn windows(&mut self, ctx: &egui::Context) {
        // ----- export -----
        let mut start: Option<ExportOptions> = None;
        let mut midi: Option<(Range, std::path::PathBuf)> = None;
        let mut close = false;
        if let Some(d) = self.export_dlg.as_mut() {
            egui::Window::new("Exporter en WAV").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut d.scene_mode, false, "Morceau entier");
                    ui.radio_value(&mut d.scene_mode, true, "Scène");
                });
                if d.scene_mode {
                    ui.horizontal(|ui| {
                        egui::ComboBox::from_id_salt("exp_scene").selected_text(self.project.scenes.get(d.scene).map(|s| s.name.clone()).unwrap_or_default()).show_ui(ui, |ui| {
                            for (i, s) in self.project.scenes.iter().enumerate() {
                                ui.selectable_value(&mut d.scene, i, &s.name);
                            }
                        });
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut d.passes).range(1..=64));
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Fréquence");
                    for sr in [44100u32, 48000, 96000] {
                        ui.radio_value(&mut d.sr, sr, format!("{:.1} kHz", sr as f32 / 1000.0));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Résolution");
                    for dp in [Depth::I16, Depth::I24, Depth::F32] {
                        ui.radio_value(&mut d.depth, dp, dp.label());
                    }
                });
                ui.checkbox(&mut d.tail, "Inclure la queue (reverb/delay) jusqu'au silence");
                ui.checkbox(&mut d.normalize, "Normaliser à −0,3 dBTP (crête réelle)");
                ui.checkbox(&mut d.stems, "Exporter aussi les stems (une piste par fichier + retours)");
                if d.stems && self.project.tracks.iter().any(|t| t.is_bus()) {
                    ui.checkbox(&mut d.stems_bus, "Stems par bus (bus + pistes non routées : leur somme = le mix)")
                        .on_hover_text("Sinon : un fichier par piste ET par bus. Le stem d'une piste routée est pris avant son bus (sans les effets du bus).");
                }
                ui.horizontal(|ui| {
                    ui.label("Nom");
                    ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(280.0));
                    ui.label(".wav");
                });
                ui.label(RichText::new(format!("Dossier : {}", util::exports_dir().display())).small().color(DIM));
                ui.horizontal(|ui| {
                    if ui.button("Exporter").clicked() {
                        start = Some(ExportOptions {
                            range: if d.scene_mode { Range::Scene(d.scene, d.passes) } else { Range::Song },
                            sr: d.sr,
                            depth: d.depth,
                            tail: d.tail,
                            normalize: d.normalize,
                            stems: d.stems,
                            stems_bus: d.stems_bus,
                            path: util::exports_dir().join(format!("{}.wav", util::safe_name(&d.name))),
                        });
                    }
                    if ui.button("Exporter en MIDI (.mid)").on_hover_text("Notes seulement : une piste par piste Grid, kits sur le canal 10 (pad 1 = note 36), swing appliqué").clicked() {
                        midi = Some((
                            if d.scene_mode { Range::Scene(d.scene, d.passes) } else { Range::Song },
                            util::exports_dir().join(format!("{}.mid", util::safe_name(&d.name))),
                        ));
                    }
                    if ui.button("Annuler").clicked() {
                        close = true;
                    }
                });
            });
        }
        if close {
            self.export_dlg = None;
        }
        if let Some((range, path)) = midi {
            self.export_dlg = None;
            self.export_msg = Some(match crate::midi_export::write(&self.project, range, &path) {
                Ok(()) => format!("Export MIDI terminé.\n{}", path.display()),
                Err(e) => format!("Échec de l'export MIDI : {e}"),
            });
        }
        if let Some(opt) = start {
            self.export_dlg = None;
            let job = ExportJob { progress: Arc::new(AtomicU32::new(0)), cancel: Arc::new(AtomicBool::new(false)), result: Arc::new(Mutex::new(None)) };
            let (p, c, r) = (job.progress.clone(), job.cancel.clone(), job.result.clone());
            let project = self.project.clone();
            std::thread::spawn(move || {
                let res = export::run(&project, &opt, &p, &c);
                *r.lock().unwrap() = Some(res);
            });
            self.export_job = Some(job);
        }
        let mut finished = None;
        if let Some(job) = &self.export_job {
            let prog = job.progress.load(Ordering::Relaxed) as f32 / 1000.0;
            egui::Window::new("Export en cours").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.add(egui::ProgressBar::new(prog).show_percentage());
                if ui.button("Annuler").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            });
            if let Some(res) = job.result.lock().unwrap().take() {
                finished = Some(res);
            }
        }
        if let Some(res) = finished {
            self.export_job = None;
            self.export_msg = Some(match res {
                Ok(r) => {
                    let mut s = format!("Export terminé : {} fichier(s), {:.1} s, crête réelle {:.1} dBTP.\n{}", r.files.len(), r.seconds, r.peak_db, r.files[0].display());
                    if r.clipped {
                        s.push_str("\n⚠ Le signal dépassait 0 dBFS et a été écrêté : relance avec « Normaliser » ou baisse le master.");
                    }
                    s
                }
                Err(e) => format!("Échec de l'export : {e}"),
            });
        }
        let mut close_msg = false;
        if let Some(m) = &self.export_msg {
            egui::Window::new("Export").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label(m);
                ui.horizontal(|ui| {
                    if ui.button("Ouvrir le dossier").clicked() {
                        let _ = std::process::Command::new("explorer").arg(util::exports_dir()).spawn();
                    }
                    if ui.button("OK").clicked() {
                        close_msg = true;
                    }
                });
            });
        }
        if close_msg {
            self.export_msg = None;
        }

        // ----- réglages -----
        if self.show_settings {
            let mut open = true;
            let mut restart = false;
            let mut midi_pick: Option<Option<String>> = None;
            egui::Window::new("Audio et MIDI").open(&mut open).resizable(false).show(ctx, |ui| {
                let devices = audio::output_devices();
                let cur = self.audio.as_ref().map(|a| a.device.clone()).unwrap_or_else(|| "—".into());
                ui.horizontal(|ui| {
                    ui.label("Sortie");
                    egui::ComboBox::from_id_salt("dev").width(260.0).selected_text(&cur).show_ui(ui, |ui| {
                        for d in devices {
                            if ui.selectable_label(cur == d, &d).clicked() {
                                self.settings.device = Some(d);
                                restart = true;
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label("Buffer");
                    for b in [None, Some(128u32), Some(256), Some(512), Some(1024)] {
                        let t = b.map(|x| x.to_string()).unwrap_or_else(|| "Auto".into());
                        if ui.selectable_label(self.settings.buffer == b, t).clicked() {
                            self.settings.buffer = b;
                            restart = true;
                        }
                    }
                });
                if let Some(a) = &self.audio {
                    ui.label(RichText::new(format!("{} Hz · {}", a.sr, a.device)).small().color(DIM));
                }
                ui.horizontal(|ui| {
                    ui.label("Qualité en direct");
                    for (eco, t, h) in [
                        (false, "Maximale", "Qualité de l'étape 7bis : modulations tous les 4 échantillons, filtres ×4, Distortion ×8"),
                        (true, "Économe", "Si l'ordinateur décroche : modulations tous les 8, samples 32 points (filtres ×4 et Distortion ×8 gardés)"),
                    ] {
                        if ui.selectable_label(self.settings.live_eco == eco, t).on_hover_text(h).clicked() && self.settings.live_eco != eco {
                            self.settings.live_eco = eco;
                            self.settings.save();
                            self.send(Cmd::SetLiveEco(eco));
                        }
                    }
                });
                ui.label(RichText::new("L'export et les sons de la bibliothèque sont toujours rendus au maximum (modulations à chaque échantillon).").small().color(DIM));
                ui.separator();
                if ui.checkbox(&mut self.settings.scene_queue, "Mode live : changer de scène à la fin de la scène en cours").on_hover_text("Décoché : la scène cliquée (ou ⏮/⏭) part tout de suite").changed() {
                    self.settings.save();
                }
                if let Some(e) = &self.audio_err {
                    ui.colored_label(Color32::RED, e);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Entrée MIDI");
                    let cur = self.settings.midi_port.clone().unwrap_or_else(|| "Aucune".into());
                    egui::ComboBox::from_id_salt("midi").width(220.0).selected_text(cur).show_ui(ui, |ui| {
                        for p in self.midi_ports.clone() {
                            if ui.selectable_label(false, &p).clicked() {
                                midi_pick = Some(Some(p));
                            }
                        }
                    });
                    if ui.button("↻").on_hover_text("Rafraîchir").clicked() {
                        midi_pick = Some(self.settings.midi_port.clone());
                    }
                });
                ui.label(RichText::new("Clavier ordi (AZERTY) : Q S D F G H J K (+ Z E T Y U O P) = notes, W / X = octave.").small().color(DIM));
                ui.label(RichText::new(SHORTCUTS).small().color(DIM));
                ui.label(RichText::new(format!("Données : {}", util::data_dir().display())).small().color(DIM));
            });
            if restart {
                self.settings.save();
                self.start_audio();
            }
            if let Some(p) = midi_pick {
                self.connect_midi(p);
                self.settings.save();
            }
            self.show_settings = open;
        }

        // ----- projets -----
        if self.show_projects {
            let mut open = true;
            let mut to_open: Option<PathBuf> = None;
            egui::Window::new("Projets").open(&mut open).resizable(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("➕ Nouveau").clicked() {
                        self.confirm_new = true;
                    }
                    if ui.button("💾 Enregistrer sous…").clicked() {
                        self.save_as = Some(self.project.name.clone());
                    }
                    if ui.button("Parcourir…").clicked() {
                        if let Some(d) = rfd::FileDialog::new().set_directory(util::projects_dir()).pick_folder() {
                            to_open = Some(d);
                        }
                    }
                });
                ui.separator();
                let mut dirs: Vec<PathBuf> = std::fs::read_dir(util::projects_dir()).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.join("project.json").exists()).collect()).unwrap_or_default();
                dirs.sort();
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for d in dirs {
                        let name = d.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        let cur = self.project_dir.as_ref() == Some(&d);
                        if ui.selectable_label(cur, name).clicked() {
                            to_open = Some(d);
                        }
                    }
                });
            });
            if let Some(d) = to_open {
                self.open_project(&d);
                open = false;
            }
            self.show_projects = open;
        }
        if self.confirm_new {
            egui::Window::new("Nouveau projet").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label("Le projet actuel non enregistré sera perdu (une sauvegarde auto existe dans Projects\\_autosave).");
                ui.horizontal(|ui| {
                    if ui.button("Nouveau projet vide").clicked() {
                        self.project = Project::default();
                        self.project.new_track(true, "Drums", None);
                        self.after_new_project();
                    }
                    if ui.button("Partir de la démo").clicked() {
                        self.project = demo_with_library(&self.lib);
                        self.after_new_project();
                    }
                    if ui.button("Annuler").clicked() {
                        self.confirm_new = false;
                    }
                });
            });
        }
        let mut save_to: Option<PathBuf> = None;
        let mut cancel = false;
        if let Some(name) = self.save_as.as_mut() {
            egui::Window::new("Enregistrer le projet").collapsible(false).resizable(false).show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Nom");
                    ui.text_edit_singleline(name);
                });
                ui.horizontal(|ui| {
                    if ui.button("Enregistrer").clicked() && !name.trim().is_empty() {
                        save_to = Some(util::projects_dir().join(util::safe_name(name)));
                    }
                    if ui.button("Annuler").clicked() {
                        cancel = true;
                    }
                });
            });
        }
        if let Some(d) = save_to {
            self.project.name = self.save_as.take().unwrap_or_default().trim().to_string();
            self.save_project_to(&d);
        }
        if cancel {
            self.save_as = None;
        }
    }

    fn after_new_project(&mut self) {
        self.project_undo.reset(&self.project);
        self.project_dir = None;
        self.sel_track = 0;
        self.sel_pattern = 0;
        self.forge_target = None;
        self.confirm_new = false;
        self.show_projects = false;
        self.send(Cmd::Stop);
    }

    pub fn refresh_library(&mut self) {
        self.lib = library::list();
        // la liste est retriée : les indices sélectionnés ne valent plus
        self.lib_sel = None;
        self.lib_rename = None;
    }

    /// Ajoute ou retire un son des favoris (écrit dans son meta.json).
    pub fn lib_toggle_fav(&mut self, i: usize) {
        let Some(it) = self.lib.get(i) else { return };
        let mut ni = it.clone();
        ni.fav = !ni.fav;
        match library::write_meta(&ni) {
            Ok(()) => self.lib[i] = ni,
            Err(e) => self.toast(e),
        }
    }

    /// Indices visibles avec la vue, la catégorie, les étiquettes et la recherche données.
    pub fn lib_visible(&self, cat: Option<&str>, tags: &[String], text: &str) -> Vec<usize> {
        (0..self.lib.len()).filter(|&i| library::visible(&self.lib[i], self.settings.lib_view, cat, tags, text)).collect()
    }

    /// Ouvre l'instrument d'une piste dans Forge.
    pub fn edit_track_in_forge(&mut self, id: u32) {
        if let Some(t) = self.project.tracks.iter().find(|t| t.id == id) {
            if let TrackKind::Synth { preset, .. } = &t.kind {
                let (p, w) = Patch::from_file(&preset.0, None);
                self.patch = p;
                self.patch_undo.reset(&self.patch);
                self.forge_target = Some(id);
                self.tab = Tab::Forge;
                if !w.is_empty() {
                    self.toast(w.join(" · "));
                }
            }
        }
    }

    pub fn add_synth_track_from(&mut self, name: &str, file: PatchFile, lib_id: Option<String>) {
        if self.project.tracks.len() >= MAX_TRACKS {
            self.toast("16 pistes maximum");
            return;
        }
        let id = self.project.new_track(false, name, Some(file));
        if let Some(t) = self.project.tracks.iter_mut().find(|t| t.id == id) {
            if let TrackKind::Synth { lib_id: l, .. } = &mut t.kind {
                *l = lib_id;
            }
        }
        self.sel_track = self.project.tracks.len() - 1;
        self.sel_pattern = 0;
    }

    pub fn mod_amount_for(&self, param: usize) -> f32 {
        self.patch
            .mods
            .iter()
            .filter(|m| !m.bypass && m.dst == crate::dsp::patch::ModDst::Param(param))
            .map(|m| m.amt)
            .sum()
    }

    pub fn add_mod(&mut self, src: ModSrc, dst: crate::dsp::patch::ModDst) {
        if self.patch.mods.len() >= 64 {
            self.toast("64 modulations maximum");
            return;
        }
        if self.patch.mods.iter().any(|m| m.src == src && m.dst == dst) {
            return;
        }
        if let crate::dsp::patch::ModDst::Fx { .. } = dst {
            if !src.is_global() {
                self.toast("Les effets ne se modulent que par les macros, mod wheel, pitch bend ou aftertouch");
                return;
            }
        }
        self.patch.mods.push(crate::dsp::patch::ModRow { src, dst, amt: 0.3, bipolar: false, aux: None, curve: 0.0, bypass: false });
        self.toast(format!("Modulation ajoutée : {}", src.label()));
    }
}

/// Démo : kit (sons de la bibliothèque d'usine) + basse.
pub fn demo_with_library(lib: &[LibItem]) -> Project {
    let mut p = Project::demo();
    let find = |cat: &str| lib.iter().find(|i| i.category == cat && i.kind == LibKind::OneShot);
    for t in p.tracks.iter_mut() {
        if let TrackKind::Kit { pads } = &mut t.kind {
            for (i, cat) in ["Kick", "Snare", "Hat"].iter().enumerate() {
                if let Some(it) = find(cat) {
                    pads[i].sample = Some(it.wav().to_string_lossy().to_string());
                    pads[i].name = it.name.clone();
                }
            }
        }
    }
    p
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.watch_audio();
        self.drain_audio();
        self.keyboard(ctx);
        let pointer_down = ctx.input(|i| i.pointer.any_down());

        egui::TopBottomPanel::top("top").frame(egui::Frame::new().fill(widgets::PANEL).inner_margin(egui::Margin::symmetric(8, 6))).show(ctx, |ui| self.top_bar(ui));
        egui::TopBottomPanel::bottom("status").frame(egui::Frame::new().fill(widgets::BG).inner_margin(egui::Margin::symmetric(8, 3))).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(e) = &self.audio_err {
                    ui.colored_label(Color32::RED, format!("Audio indisponible : {e}"));
                } else if self.status_t.elapsed().as_secs() < 6 && !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).small());
                } else if !self.hint.is_empty() {
                    ui.label(RichText::new(self.hint).small().color(DIM));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let name = match &self.project_dir {
                        Some(_) => self.project.name.clone(),
                        None => format!("{} (non enregistré)", self.project.name),
                    };
                    ui.label(RichText::new(name).small().color(DIM));
                    if let Some(a) = &self.audio {
                        let cpu = f32::from_bits(a.shared.cpu.load(Ordering::Relaxed));
                        ui.label(RichText::new(format!("CPU {:.0} %", cpu * 100.0)).small().color(if cpu > 0.8 { Color32::RED } else { DIM }));
                    }
                });
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Forge => self.forge_ui(ui),
            Tab::Grid => self.grid_ui(ui),
            Tab::Library => self.library_ui(ui),
        });
        self.windows(ctx);
        self.drag_ghost(ctx);
        self.dropped_files(ctx);
        self.hint = std::mem::take(&mut self.hint_next);

        self.patch_undo.track(&self.patch, pointer_down);
        self.project_undo.track(&self.project, pointer_down);
        self.sync();
        self.autosave();
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let dir = self.project_dir.clone().unwrap_or_else(|| util::projects_dir().join("_autosave"));
        let _ = self.project.save(&dir);
        self.settings.last_project = Some(dir.to_string_lossy().to_string());
        self.settings.save();
    }
}
