//! Actions d'édition partagées par les menus clic droit, le glisser-déposer et les raccourcis :
//! supprimer, dupliquer, copier/coller, sélectionner, renommer, réordonner.

use crate::app::{App, DragItem, Focus, RollDrag, Tab};
use crate::dsp::patch::Patch;
use crate::library::{self, LibKind};
use crate::seq::engine::Cmd;
use crate::seq::model::*;
use crate::ui::widgets::{ACCENT, DIM};
use egui::{RichText, Ui};
use std::sync::atomic::Ordering;

const NOTES_TAG: &str = "acafly-notes:";

impl App {
    /// Rangées de l'éditeur dans l'ordre d'affichage (pads 1→8, ou touches du haut vers le bas).
    pub fn rows_of(&self, ti: usize) -> Vec<i32> {
        match self.project.tracks.get(ti) {
            Some(t) if t.is_kit() => (0..PADS as i32).collect(),
            _ => self.roll_keys(),
        }
    }
    pub fn roll_keys(&self) -> Vec<i32> {
        (24..=108).rev().filter(|k| !self.fold || in_scale(self.project.key, self.project.scale, *k)).collect()
    }
    fn cur_pattern_mut(&mut self) -> Option<&mut Pattern> {
        let sp = self.sel_pattern;
        self.project.tracks.get_mut(self.sel_track).and_then(|t| t.patterns.get_mut(sp))
    }
    fn cur_pattern(&self) -> Option<&Pattern> {
        self.project.tracks.get(self.sel_track).and_then(|t| t.patterns.get(self.sel_pattern))
    }
    pub fn set_hint(&mut self, h: &'static str) {
        self.hint_next = h;
    }

    // ---------- raccourcis ----------
    pub fn delete_focused(&mut self) {
        match (self.tab, self.focus) {
            (Tab::Grid, Focus::Notes) => self.delete_notes(),
            (Tab::Grid, Focus::Tracks) => self.delete_track(self.sel_track),
            (Tab::Grid, Focus::Scenes) => self.delete_scene(self.sel_scene),
            (Tab::Library, _) => {
                if let Some(i) = self.lib_sel {
                    self.lib_delete(i);
                }
            }
            _ => {}
        }
    }
    pub fn duplicate_focused(&mut self) {
        match (self.tab, self.focus) {
            (Tab::Grid, Focus::Notes) => self.duplicate_notes(),
            (Tab::Grid, Focus::Tracks) => self.duplicate_track(self.sel_track),
            (Tab::Grid, Focus::Scenes) => self.duplicate_scene(self.sel_scene),
            _ => {}
        }
    }
    pub fn rename_focused(&mut self) {
        match (self.tab, self.focus) {
            (Tab::Grid, Focus::Tracks) => {
                if let Some(t) = self.project.tracks.get(self.sel_track) {
                    self.rename_track = Some((self.sel_track, t.name.clone()));
                }
            }
            (Tab::Grid, Focus::Scenes) => self.rename_scene = Some(self.sel_scene),
            (Tab::Library, _) => {
                if let Some(i) = self.lib_sel {
                    if let Some(it) = self.lib.get(i) {
                        self.lib_rename = Some((i, it.name.clone()));
                    }
                }
            }
            _ => {}
        }
    }
    /// Étendue des notes sélectionnées, arrondie au pas de la grille.
    pub fn sel_span(&self) -> Option<(i64, i64)> {
        let p = self.cur_pattern()?;
        let unit = self.grid_unit();
        let ns: Vec<&Note> = self.sel_notes.iter().filter_map(|&i| p.notes.get(i)).collect();
        let a = ns.iter().map(|n| n.start).min()? / unit * unit;
        let b = ns.iter().map(|n| n.start + n.len).max()?;
        Some((a, ((b + unit - 1) / unit * unit).min(p.len_ticks())))
    }
    pub fn select_notes_in(&mut self, a: i64, b: i64) {
        let Some(p) = self.cur_pattern() else { return };
        self.sel_notes = p.notes.iter().enumerate().filter(|(_, n)| n.start >= a && n.start < b).map(|(i, _)| i).collect();
        self.focus = Focus::Notes;
    }
    /// Boucle d'édition sur [a, b) du pattern affiché, dans la scène en cours (le pattern y est mis s'il n'y est pas).
    pub fn loop_here(&mut self, a: i64, b: i64) {
        let Some(tid) = self.project.tracks.get(self.sel_track).map(|t| t.id) else { return };
        let scene = self.audio.as_ref().map(|x| x.shared.scene.load(Ordering::Relaxed)).unwrap_or(self.sel_scene);
        let sp = self.sel_pattern;
        if let Some(s) = self.project.scenes.get_mut(scene) {
            if s.pattern_for(tid) != Some(sp) {
                s.set_pattern(tid, Some(sp));
            }
        }
        self.set_loop(Some((scene, a, b)));
        if !self.is_playing() {
            self.send(Cmd::Play { scene, song_mode: self.song_mode });
        }
    }

    /// Échap : d'abord la sélection de notes, puis la zone de temps, puis la boucle.
    pub fn escape(&mut self) {
        if !self.sel_notes.is_empty() || self.rename_track.is_some() {
            self.sel_notes.clear();
            self.rename_track = None;
        } else if self.time_sel.is_some() {
            self.time_sel = None;
        } else if self.loop_region.is_some() {
            self.set_loop(None);
        }
        self.roll_drag = RollDrag::None;
    }
    /// Flèches : déplacent les notes sélectionnées, sinon changent de piste ou de scène.
    pub fn arrow(&mut self, steps: i64, drow: i32) -> bool {
        if self.tab != Tab::Grid {
            return false;
        }
        match self.focus {
            Focus::Notes if !self.sel_notes.is_empty() => {
                let rows = self.rows_of(self.sel_track);
                let unit = self.grid_unit();
                let mut sel = self.sel_notes.clone();
                if let Some(p) = self.cur_pattern_mut() {
                    let orig: Vec<(usize, Note)> = sel.iter().filter_map(|&i| p.notes.get(i).cloned().map(|n| (i, n))).collect();
                    p.move_notes(&orig, steps * unit, drow, &rows);
                    p.sort_keep(&mut sel);
                }
                self.sel_notes = sel;
                true
            }
            Focus::Tracks if drow != 0 && !self.project.tracks.is_empty() => {
                let n = self.project.tracks.len() as i32;
                self.select_track((self.sel_track as i32 + drow.signum()).clamp(0, n - 1) as usize);
                true
            }
            Focus::Scenes if drow != 0 => {
                let n = self.project.scenes.len() as i32;
                self.sel_scene = (self.sel_scene as i32 + drow.signum()).clamp(0, n - 1) as usize;
                true
            }
            _ => false,
        }
    }

    // ---------- notes ----------
    pub fn select_all_notes(&mut self) {
        if self.tab != Tab::Grid {
            return;
        }
        self.focus = Focus::Notes;
        self.sel_notes = (0..self.cur_pattern().map(|p| p.notes.len()).unwrap_or(0)).collect();
    }
    pub fn delete_notes(&mut self) {
        let sel = std::mem::take(&mut self.sel_notes);
        if let Some(p) = self.cur_pattern_mut() {
            p.delete_notes(&sel);
        }
    }
    pub fn duplicate_notes(&mut self) {
        let unit = self.grid_unit();
        let sel = self.sel_notes.clone();
        if let Some(p) = self.cur_pattern_mut() {
            let s = p.duplicate_notes(&sel, unit);
            self.sel_notes = s;
        }
    }
    pub fn set_sel_velocity(&mut self, v: f32) {
        let sel = self.sel_notes.clone();
        if let Some(p) = self.cur_pattern_mut() {
            for i in sel {
                if let Some(n) = p.notes.get_mut(i) {
                    n.vel = v;
                }
            }
        }
    }
    /// Copie la sélection (tout le pattern si rien n'est sélectionné), aussi dans le presse-papiers Windows
    /// pour que Ctrl+V déclenche un collage.
    pub fn copy_notes(&mut self, ctx: &egui::Context, cut: bool) {
        if self.tab != Tab::Grid || self.focus != Focus::Notes {
            return;
        }
        let Some(p) = self.cur_pattern() else { return };
        let notes = if self.sel_notes.is_empty() { p.notes.clone() } else { p.copy_notes(&self.sel_notes) };
        if notes.is_empty() {
            return;
        }
        ctx.copy_text(format!("{NOTES_TAG}{}", serde_json::to_string(&notes).unwrap_or_default()));
        self.toast(format!("{} note(s) {}", notes.len(), if cut { "coupée(s)" } else { "copiée(s)" }));
        self.clip_notes = notes;
        if cut {
            if self.sel_notes.is_empty() {
                self.select_all_notes();
            }
            self.delete_notes();
        }
    }
    pub fn paste_text(&mut self, text: &str) {
        if self.tab != Tab::Grid {
            return;
        }
        if let Some(json) = text.strip_prefix(NOTES_TAG) {
            if let Ok(n) = serde_json::from_str::<Vec<Note>>(json) {
                self.clip_notes = n;
            }
            self.paste_notes_at(None);
        }
    }
    /// Colle aux positions d'origine, ou à partir de `at` (tick).
    pub fn paste_notes_at(&mut self, at: Option<i64>) {
        let kit = self.project.tracks.get(self.sel_track).map(|t| t.is_kit()).unwrap_or(false);
        let notes: Vec<Note> = self.clip_notes.iter().filter(|n| !kit || (n.key as usize) < PADS).cloned().collect();
        if notes.is_empty() {
            return;
        }
        let first = notes.iter().map(|n| n.start).min().unwrap_or(0);
        let offset = at.map(|t| t - first).unwrap_or(0);
        if let Some(p) = self.cur_pattern_mut() {
            let s = p.paste_notes(&notes, offset);
            self.sel_notes = s;
        }
        self.focus = Focus::Notes;
    }

    /// Menu clic droit de l'éditeur (piano roll et pads).
    pub fn notes_menu(&mut self, ui: &mut Ui) {
        let n = self.sel_notes.len();
        ui.label(RichText::new(if n == 0 { "Aucune note sélectionnée".to_string() } else { format!("{n} note(s) sélectionnée(s)") }).small().color(DIM));
        // boucle : sur la sélection, sinon sur la zone de temps, sinon sur la mesure cliquée
        let span = self.sel_span().or(self.time_sel).unwrap_or_else(|| {
            let a = self.ctx_tick / BAR * BAR;
            (a, a + BAR)
        });
        if ui.button(format!("🔁 Boucler {} → {}", crate::util::tick_label(span.0), crate::util::tick_label(span.1))).clicked() {
            self.loop_here(span.0, span.1);
            ui.close_menu();
        }
        if self.loop_region.is_some() && ui.add(egui::Button::new("Arrêter la boucle").shortcut_text("Échap")).clicked() {
            self.set_loop(None);
            ui.close_menu();
        }
        ui.separator();
        if n > 0 {
            let mut v = {
                let p = self.cur_pattern();
                let vs: Vec<f32> = self.sel_notes.iter().filter_map(|&i| p.and_then(|p| p.notes.get(i)).map(|n| n.vel)).collect();
                vs.iter().sum::<f32>() / vs.len().max(1) as f32
            };
            if ui.add(egui::Slider::new(&mut v, 0.05..=1.0).text("Vélocité").fixed_decimals(2)).changed() {
                self.set_sel_velocity(v);
            }
            if ui.add(egui::Button::new("Dupliquer").shortcut_text("Ctrl+D")).clicked() {
                self.duplicate_notes();
                ui.close_menu();
            }
            if ui.add(egui::Button::new("Copier").shortcut_text("Ctrl+C")).clicked() {
                self.copy_notes(ui.ctx(), false);
                ui.close_menu();
            }
            if ui.add(egui::Button::new("Couper").shortcut_text("Ctrl+X")).clicked() {
                self.copy_notes(ui.ctx(), true);
                ui.close_menu();
            }
            if ui.add(egui::Button::new("Supprimer").shortcut_text("Suppr")).clicked() {
                self.delete_notes();
                ui.close_menu();
            }
        }
        if !self.clip_notes.is_empty() {
            if ui.add(egui::Button::new("Coller ici")).clicked() {
                self.paste_notes_at(Some(self.ctx_tick));
                ui.close_menu();
            }
            if ui.add(egui::Button::new("Coller à la même place").shortcut_text("Ctrl+V")).clicked() {
                self.paste_notes_at(None);
                ui.close_menu();
            }
        }
        ui.separator();
        if ui.add(egui::Button::new("Tout sélectionner").shortcut_text("Ctrl+A")).clicked() {
            self.select_all_notes();
            ui.close_menu();
        }
        if n > 0 && ui.add(egui::Button::new("Désélectionner").shortcut_text("Échap")).clicked() {
            self.sel_notes.clear();
            ui.close_menu();
        }
        if ui.button("Vider le pattern").clicked() {
            if let Some(p) = self.cur_pattern_mut() {
                p.notes.clear();
            }
            self.sel_notes.clear();
            ui.close_menu();
        }
    }

    // ---------- patterns ----------
    pub fn pattern_menu(&mut self, ui: &mut Ui, pi: usize) {
        let ti = self.sel_track;
        let Some(npat) = self.project.tracks.get(ti).map(|t| t.patterns.len()) else { return };
        ui.label(RichText::new(format!("Pattern {}", pi + 1)).strong().color(ACCENT));
        if npat < MAX_PATTERNS && ui.button("Dupliquer").clicked() {
            let p = self.project.tracks[ti].patterns[pi].clone();
            self.project.tracks[ti].patterns.insert(pi + 1, p);
            // les scènes pointent par index : décaler ceux qui suivent
            let tid = self.project.tracks[ti].id;
            for s in self.project.scenes.iter_mut() {
                if let Some(Some(x)) = s.slots.iter_mut().find(|(id, _)| *id == tid).map(|sl| &mut sl.1) {
                    if *x > pi {
                        *x += 1;
                    }
                }
            }
            self.sel_pattern = pi + 1;
            ui.close_menu();
        }
        if ui.button("Copier le pattern").clicked() {
            self.clip_pattern = Some(self.project.tracks[ti].patterns[pi].clone());
            self.toast(format!("Pattern {} copié", pi + 1));
            ui.close_menu();
        }
        if let Some(c) = self.clip_pattern.clone() {
            if ui.button("Coller (remplace ce pattern)").clicked() {
                let kit = self.project.tracks[ti].is_kit();
                let mut c = c;
                if kit {
                    c.notes.retain(|n| (n.key as usize) < PADS);
                }
                self.project.tracks[ti].patterns[pi] = c;
                self.sel_notes.clear();
                ui.close_menu();
            }
        }
        if ui.button("Vider").clicked() {
            self.project.tracks[ti].patterns[pi].notes.clear();
            self.sel_notes.clear();
            ui.close_menu();
        }
        if npat > 1 && ui.add(egui::Button::new("Supprimer")).clicked() {
            self.project.delete_pattern(ti, pi);
            if self.sel_pattern > pi {
                self.sel_pattern -= 1;
            }
            self.sel_pattern = self.sel_pattern.min(npat - 2);
            self.sel_notes.clear();
            ui.close_menu();
        }
    }

    // ---------- pistes ----------
    pub fn select_track(&mut self, ti: usize) {
        if ti >= self.project.tracks.len() {
            return;
        }
        if ti != self.sel_track {
            self.roll_scroll_key = -1;
        }
        self.sel_track = ti;
        self.sel_pattern = self.current_pattern_of(ti);
        self.sel_auto = self.current_auto_of(ti).unwrap_or(0);
        if self.record {
            let id = self.project.tracks[ti].id;
            self.send(Cmd::SetRecord(Some(id)));
        }
    }
    pub fn delete_track(&mut self, ti: usize) {
        let Some(t) = self.project.tracks.get(ti) else { return };
        let (id, name) = (t.id, t.name.clone());
        self.project.delete_track(ti);
        if self.forge_target == Some(id) {
            self.forge_target = None;
        }
        if ti < self.sel_track || self.sel_track >= self.project.tracks.len() {
            self.sel_track = self.sel_track.saturating_sub(1);
        }
        self.sel_pattern = self.current_pattern_of(self.sel_track);
        self.sel_notes.clear();
        self.roll_drag = RollDrag::None;
        self.roll_scroll_key = -1;
        self.rename_track = None;
        self.toast(format!("Piste « {name} » supprimée (Ctrl+Z pour annuler)"));
    }
    pub fn duplicate_track(&mut self, ti: usize) {
        match self.project.duplicate_track(ti) {
            Some(n) => self.select_track(n),
            None => self.toast("16 pistes maximum"),
        }
    }
    pub fn move_track(&mut self, from: usize, to: usize) {
        let sel_id = self.project.tracks.get(self.sel_track).map(|t| t.id);
        move_item(&mut self.project.tracks, from, to);
        if let Some(i) = sel_id.and_then(|id| self.project.track_index(id)) {
            self.sel_track = i;
        }
        self.rename_track = None;
    }

    // ---------- scènes ----------
    pub fn play_scene(&mut self, si: usize) {
        if self.is_playing() && self.settings.scene_queue {
            self.send(Cmd::QueueScene(si));
        } else {
            self.send(Cmd::Play { scene: si, song_mode: self.song_mode });
        }
    }
    pub fn delete_scene(&mut self, si: usize) {
        let name = self.project.scenes.get(si).map(|s| s.name.clone()).unwrap_or_default();
        if self.project.delete_scene(si) {
            self.sel_scene = self.sel_scene.min(self.project.scenes.len() - 1);
            let playing = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
            if playing >= self.project.scenes.len() {
                self.send(Cmd::Stop);
            }
            self.toast(format!("Scène « {name} » supprimée (Ctrl+Z pour annuler)"));
        } else {
            self.toast("Il faut garder au moins une scène");
        }
    }
    pub fn duplicate_scene(&mut self, si: usize) {
        match self.project.duplicate_scene(si) {
            Some(n) => self.sel_scene = n,
            None => self.toast("64 scènes maximum"),
        }
    }
    pub fn move_scene(&mut self, from: usize, to: usize) {
        self.sel_scene = move_item(&mut self.project.scenes, from, to);
    }

    // ---------- bibliothèque ----------
    pub fn lib_preview(&mut self, i: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        let smp = App::load_sample_cached(&mut self.samples, &it.wav().to_string_lossy());
        if smp.is_none() {
            self.toast("Fichier son introuvable");
        }
        self.send(Cmd::PreviewSample(smp));
    }
    pub fn lib_delete(&mut self, i: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        match library::trash(&it) {
            Ok(dst) => {
                self.lib_trash.push((it.dir.clone(), dst));
                self.lib_sel = None;
                self.lib_rename = None;
                self.toast(format!("« {} » mis à la corbeille (Ctrl+Z pour restaurer)", it.name));
                self.refresh_library();
            }
            Err(e) => self.toast(e),
        }
    }
    pub fn lib_restore(&mut self) {
        let Some((orig, trashed)) = self.lib_trash.pop() else { return };
        match library::restore(&orig, &trashed) {
            Ok(()) => {
                self.refresh_library();
                self.toast("Son restauré");
            }
            Err(e) => self.toast(e),
        }
    }
    pub fn lib_open_forge(&mut self, i: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        match Patch::load(&it.preset()) {
            Ok((p, w)) => {
                self.patch = p;
                self.simple = None;
                self.patch_undo.reset(&self.patch);
                self.forge_target = None;
                self.tab = Tab::Forge;
                if !w.is_empty() {
                    self.toast(w.join(" · "));
                }
            }
            Err(e) => self.toast(e),
        }
    }
    pub fn lib_to_pad(&mut self, i: usize, ti: usize, pad: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        if let Some(TrackKind::Kit { pads }) = self.project.tracks.get_mut(ti).map(|t| &mut t.kind) {
            if let Some(pd) = pads.get_mut(pad) {
                pd.sample = Some(it.wav().to_string_lossy().to_string());
                pd.name = it.name.clone();
                self.toast(format!("« {} » sur le pad {}", it.name, pad + 1));
                self.lib_preview(i);
            }
        }
    }
    /// Instrument : nouvelle piste synthé. One-shot : nouveau kit avec le son sur le pad 1.
    pub fn lib_new_track(&mut self, i: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        if self.project.tracks.len() >= MAX_TRACKS {
            self.toast("16 pistes maximum");
            return;
        }
        match it.kind {
            LibKind::Instrument => match Patch::load(&it.preset()) {
                Ok((p, _)) => self.add_synth_track_from(&it.name, p.to_file(), Some(it.id.clone())),
                Err(e) => self.toast(e),
            },
            LibKind::OneShot => {
                // la piste porte le nom du son : un kick, une piste
                self.project.new_track(true, &it.name, None);
                let ti = self.project.tracks.len() - 1;
                self.select_track(ti);
                self.lib_to_pad(i, ti, 0);
                self.sel_pad = 0;
            }
        }
    }
    /// Nouvelle piste « sample mélodique » : le son joué sur tout le clavier (note d'origine = sa note de référence).
    pub fn lib_new_sampler(&mut self, i: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        let s = SamplerSettings { sample: Some(it.wav().to_string_lossy().to_string()), source: it.name.clone(), lib_id: Some(it.id.clone()), root: it.note, ..SamplerSettings::default() };
        self.add_sampler_track(&it.name, s);
    }
    /// Pad de kit → piste « sample mélodique » à part (accord du pad repris).
    pub fn pad_to_sampler(&mut self, ti: usize, pad: usize) {
        let Some(TrackKind::Kit { pads }) = self.project.tracks.get(ti).map(|t| &t.kind) else { return };
        let Some(pd) = pads.get(pad).cloned() else { return };
        let Some(path) = pd.sample.clone() else {
            self.toast("Pad vide");
            return;
        };
        let name = if pd.name.is_empty() { format!("Pad {}", pad + 1) } else { pd.name.clone() };
        let s = SamplerSettings { sample: Some(path), source: name.clone(), root: 60, tune: pd.tune, level: pd.level, ..SamplerSettings::default() };
        self.add_sampler_track(&name, s);
    }
    pub fn add_sampler_track(&mut self, name: &str, s: SamplerSettings) {
        if self.project.tracks.len() >= MAX_TRACKS {
            self.toast("16 pistes maximum");
            return;
        }
        let id = self.project.new_track(true, name, None);
        if let Some(t) = self.project.tracks.iter_mut().find(|t| t.id == id) {
            t.kind = TrackKind::Sampler(s);
        }
        self.select_track(self.project.tracks.len() - 1);
        self.roll_scroll_key = -1;
        self.toast(format!("Piste sample mélodique « {name} » : joue-la sur tout le clavier"));
    }

    /// Son déposé sur une piste : kit = premier pad libre (sinon le pad sélectionné), synthé = remplace l'instrument.
    pub fn lib_on_track(&mut self, i: usize, ti: usize) {
        let Some(it) = self.lib.get(i).cloned() else { return };
        let Some(t) = self.project.tracks.get_mut(ti) else { return };
        match &mut t.kind {
            TrackKind::Kit { pads } => {
                let pad = pads.iter().position(|p| p.sample.is_none()).unwrap_or(self.sel_pad);
                self.lib_to_pad(i, ti, pad);
            }
            TrackKind::Sampler(sm) => {
                sm.sample = Some(it.wav().to_string_lossy().to_string());
                sm.source = it.name.clone();
                sm.lib_id = Some(it.id.clone());
                sm.root = it.note;
                t.name = it.name.clone();
                self.toast(format!("Sample remplacé par « {} »", it.name));
            }
            TrackKind::Bus => {
                self.toast("Un bus ne joue pas de son : dépose-le sur une piste kit, synthé ou sample");
            }
            TrackKind::Synth { preset, lib_id } => {
                if it.kind != LibKind::Instrument {
                    self.toast("Un one-shot va sur un pad de kit, pas sur une piste synthé");
                    return;
                }
                match Patch::load(&it.preset()) {
                    Ok((p, _)) => {
                        **preset = PatchFileWrap(p.to_file());
                        *lib_id = Some(it.id.clone());
                        t.name = it.name.clone();
                        // sinon sync() recopierait le patch de Forge par-dessus
                        if self.forge_target == Some(t.id) {
                            self.forge_target = None;
                        }
                        self.toast(format!("Instrument remplacé par « {} »", it.name));
                    }
                    Err(e) => self.toast(e),
                }
            }
        }
        self.select_track(ti);
    }

    // ---------- glisser-déposer ----------
    /// Étiquette qui suit la souris pendant un glisser-déposer.
    pub fn drag_ghost(&self, ctx: &egui::Context) {
        let Some(item) = egui::DragAndDrop::payload::<DragItem>(ctx) else { return };
        let Some(pos) = ctx.pointer_latest_pos() else { return };
        let text = match *item {
            DragItem::Track(i) => self.project.tracks.get(i).map(|t| t.name.clone()),
            DragItem::Scene(i) => self.project.scenes.get(i).map(|s| s.name.clone()),
            DragItem::Lib(i) => self.lib.get(i).map(|it| it.name.clone()),
        };
        let Some(text) = text else { return };
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("dnd_ghost")));
        let font = egui::FontId::proportional(12.0);
        let galley = p.layout_no_wrap(text, font, egui::Color32::WHITE);
        let r = egui::Rect::from_min_size(pos + egui::vec2(14.0, 6.0), galley.size() + egui::vec2(12.0, 6.0));
        p.rect_filled(r, egui::CornerRadius::same(4), ACCENT.gamma_multiply(0.85));
        p.galley(r.min + egui::vec2(6.0, 3.0), galley, egui::Color32::WHITE);
    }
    /// WAV glissés depuis l'Explorateur : sur le pad sélectionné de la piste kit affichée.
    pub fn dropped_files(&mut self, ctx: &egui::Context) {
        let files: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        if files.is_empty() {
            return;
        }
        let wavs: Vec<_> = files.into_iter().filter(|p| p.extension().map(|e| e.eq_ignore_ascii_case("wav")).unwrap_or(false)).collect();
        let ti = self.sel_track;
        let kit = self.tab == Tab::Grid && self.project.tracks.get(ti).map(|t| t.is_kit()).unwrap_or(false);
        if !kit || wavs.is_empty() {
            self.toast("Déposer des fichiers WAV dans Grid, sur une piste kit (pad sélectionné et suivants)");
            return;
        }
        let first = self.sel_pad;
        if let Some(TrackKind::Kit { pads }) = self.project.tracks.get_mut(ti).map(|t| &mut t.kind) {
            for (k, f) in wavs.iter().enumerate() {
                if let Some(pd) = pads.get_mut(first + k) {
                    pd.sample = Some(f.to_string_lossy().to_string());
                    pd.name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                }
            }
        }
        self.toast(format!("{} son(s) placé(s) à partir du pad {}", wavs.len().min(PADS - first), first + 1));
    }
}
