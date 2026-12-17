//! Onglet Forge : oscillateurs, sub/bruit, filtres, macros, env/LFO/matrice/FX/voix, clavier.

use crate::app::{App, Bottom, LibSaveDialog};
use crate::dsp::filter::Filter;
use crate::dsp::modulators::{lfo_preview, shape};
use crate::dsp::patch::{self, FxSlot, ModDst, ModRow, Patch, TableRef};
use crate::dsp::wavetable::BUILTIN_TABLES;
use crate::library::{self, LibKind, SaveOptions, CATEGORIES};
use crate::params::{self, ModSrc, FX_ALL, IX, NUM_ENV, NUM_LFO, NUM_MACRO, OSC_NAMES, PARAMS};
use crate::seq::engine::Cmd;
use crate::ui::widgets::{self, ACCENT, DIM, MODC, PANEL2, TEXT};
use crate::util;
use egui::{pos2, vec2, Color32, CornerRadius, Id, Rect, RichText, Sense, Stroke, Ui};
use std::path::PathBuf;

pub fn param_name(idx: usize) -> String {
    let id = &PARAMS[idx].id;
    let label = PARAMS[idx].label;
    let group = if let Some(r) = id.strip_prefix("A.").or(id.strip_prefix("B.")).or(id.strip_prefix("C.")) {
        let _ = r;
        format!("Osc {}", &id[..1])
    } else if id.starts_with("filt1") {
        "Filtre 1".into()
    } else if id.starts_with("filt2") {
        "Filtre 2".into()
    } else if id.starts_with("filt.") {
        "Filtres".into()
    } else if let Some(n) = id.strip_prefix("env") {
        format!("ENV {}", &n[..1])
    } else if let Some(n) = id.strip_prefix("lfo") {
        format!("LFO {}", &n[..1])
    } else if id.starts_with("sub.") {
        "Sub".into()
    } else if id.starts_with("noise.") {
        "Bruit".into()
    } else if id.starts_with("macro") {
        return format!("Macro {}", &id[5..]);
    } else if id.starts_with("voice.") {
        "Voix".into()
    } else {
        "Global".into()
    };
    format!("{group} · {label}")
}

fn src_chip(ui: &mut Ui, src: ModSrc, active: bool) {
    src_chip_txt(ui, src, active, &format!("⚡ {}", src.label()));
}

/// Puce compacte (« ⚡ » seul) pour la barre d'onglets ENV/LFO.
fn src_chip_short(ui: &mut Ui, src: ModSrc, active: bool) {
    src_chip_txt(ui, src, active, "⚡");
}

fn src_chip_txt(ui: &mut Ui, src: ModSrc, active: bool, text: &str) {
    let txt = RichText::new(text).small().color(if active { Color32::BLACK } else { MODC });
    ui.dnd_drag_source(Id::new(("modsrc", format!("{src:?}"))), src, |ui| {
        egui::Frame::new().fill(if active { MODC } else { PANEL2 }).corner_radius(CornerRadius::same(3)).inner_margin(egui::Margin::symmetric(4, 1)).show(ui, |ui| {
            ui.label(txt);
        });
    })
    .response
    .on_hover_text(format!("{} : glisser sur un knob pour moduler", src.label()));
}

impl App {
    /// Knob lié à un paramètre du patch (glisser une source dessus = modulation, clic droit = modulations).
    pub fn pk(&mut self, ui: &mut Ui, idx: usize, label: Option<&str>) -> egui::Response {
        let def = &PARAMS[idx];
        let mut v = self.patch.p[idx];
        let m = self.mod_amount_for(idx);
        let r = widgets::knob(ui, def, &mut v, m, label);
        if r.changed() {
            self.patch.p[idx] = v;
        }
        if let Some(src) = r.dnd_release_payload::<ModSrc>() {
            self.add_mod(*src, ModDst::Param(idx));
        }
        let has = self.patch.mods.iter().any(|m| m.dst == ModDst::Param(idx));
        if has {
            r.context_menu(|ui| {
                ui.label(RichText::new(param_name(idx)).strong());
                let mut remove = None;
                for (i, m) in self.patch.mods.iter_mut().enumerate().filter(|(_, m)| m.dst == ModDst::Param(idx)) {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(m.src.label()).color(MODC));
                        ui.add(egui::Slider::new(&mut m.amt, -1.0..=1.0).fixed_decimals(2));
                        ui.checkbox(&mut m.bipolar, "±");
                        if ui.small_button("✖").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.patch.mods.remove(i);
                }
            });
        }
        r
    }

    fn pcombo(&mut self, ui: &mut Ui, idx: usize, width: f32) -> bool {
        let mut v = self.patch.p[idx];
        let ch = widgets::enum_combo(ui, ("pc", idx), &PARAMS[idx], &mut v, width);
        if ch {
            self.patch.p[idx] = v;
        }
        ch
    }

    fn pint(&mut self, ui: &mut Ui, idx: usize, label: &str) {
        let d = &PARAMS[idx];
        let mut v = self.patch.p[idx] as i32;
        ui.vertical(|ui| {
            ui.label(RichText::new(label).small().color(DIM));
            if ui.add(egui::DragValue::new(&mut v).range(d.min as i32..=d.max as i32).speed(0.1)).changed() {
                self.patch.p[idx] = v as f32;
            }
        });
    }

    pub fn forge_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let mut expert = self.settings.forge_expert;
            ui.selectable_value(&mut expert, false, RichText::new("Simple").strong()).on_hover_text("Quelques réglages clairs, expliqués au survol");
            ui.selectable_value(&mut expert, true, RichText::new("Expert").strong()).on_hover_text("Tous les réglages de Forge");
            if expert != self.settings.forge_expert {
                self.settings.forge_expert = expert;
                self.settings.save();
            }
        });
        self.forge_header(ui);
        ui.add_space(4.0);
        if !self.settings.forge_expert {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                self.simple_ui(ui);
                ui.add_space(4.0);
                self.keyboard_ui(ui);
            });
            self.lib_save_window(ui.ctx());
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // fenêtre étroite : SUB/BRUIT passent sur la rangée des filtres, les macros en dessous
            let narrow = ui.available_width() < 1190.0;
            ui.horizontal_top(|ui| {
                for o in 0..3 {
                    self.osc_panel(ui, o);
                }
                if !narrow {
                    ui.vertical(|ui| {
                        self.sub_panel(ui);
                        self.noise_panel(ui);
                    });
                }
            });
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                if narrow {
                    ui.vertical(|ui| {
                        self.sub_panel(ui);
                        self.noise_panel(ui);
                    });
                }
                self.filter_panel(ui, 0);
                self.filter_panel(ui, 1);
                if !narrow {
                    self.macros_panel(ui);
                }
            });
            if narrow {
                ui.add_space(4.0);
                self.macros_panel(ui);
            }
            ui.add_space(4.0);
            self.bottom_panel(ui);
            ui.add_space(4.0);
            self.keyboard_ui(ui);
        });
        self.lib_save_window(ui.ctx());
    }

    fn macros_panel(&mut self, ui: &mut Ui) {
                widgets::section(ui, "MACROS", |ui| {
                    ui.horizontal(|ui| {
                        for m in 0..NUM_MACRO {
                            ui.vertical(|ui| {
                                let idx = IX.macros[m];
                                self.pk(ui, idx, Some(&format!("M{}", m + 1)));
                                src_chip(ui, ModSrc::Macro(m as u8), false);
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sources :").small().color(DIM));
                        for s in [ModSrc::Vel, ModSrc::Note, ModSrc::Rand, ModSrc::ModWheel, ModSrc::PitchBend, ModSrc::Aftertouch] {
                            src_chip(ui, s, false);
                        }
                    });
                });
    }

    fn forge_header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Preset").color(DIM));
            ui.add(egui::TextEdit::singleline(&mut self.patch.name).desired_width(170.0));
            egui::ComboBox::from_id_salt("cat").width(80.0).selected_text(self.patch.category.clone()).show_ui(ui, |ui| {
                for c in CATEGORIES {
                    ui.selectable_value(&mut self.patch.category, c.to_string(), *c);
                }
            });
            ui.menu_button("Presets ⏷", |ui| {
                ui.label(RichText::new("Usine").small().color(DIM));
                for p in patch::factory_presets() {
                    if ui.button(format!("{} ({})", p.name, p.category)).clicked() {
                        self.load_patch(p);
                        ui.close_menu();
                    }
                }
                ui.separator();
                ui.label(RichText::new("Mes presets").small().color(DIM));
                let mut files: Vec<PathBuf> = std::fs::read_dir(util::presets_dir()).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().map(|e| e == "json").unwrap_or(false)).collect()).unwrap_or_default();
                files.sort();
                for f in files {
                    let n = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    if ui.button(n).clicked() {
                        match Patch::load(&f) {
                            Ok((p, w)) => {
                                self.load_patch(p);
                                if !w.is_empty() {
                                    self.toast(w.join(" · "));
                                }
                            }
                            Err(e) => self.toast(e),
                        }
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button("Init").clicked() {
                    self.load_patch(Patch::default());
                    ui.close_menu();
                }
            });
            if ui.button("💾 Preset").on_hover_text("Enregistrer dans Musique\\acaFly Studio\\Presets").clicked() {
                let dir = util::presets_dir();
                let path = dir.join(format!("{}.json", util::safe_name(&self.patch.name)));
                let p = library::localize_patch(&self.patch, &dir);
                match p.save(&path) {
                    Ok(()) => self.toast(format!("Preset enregistré : {}", path.display())),
                    Err(e) => self.toast(e),
                }
            }
            if ui.add(egui::Button::new(RichText::new("➕ Enregistrer dans la bibliothèque").strong().color(Color32::BLACK)).fill(ACCENT)).clicked() {
                let one = matches!(self.patch.category.as_str(), "Kick" | "Snare" | "Clap" | "Hat" | "Perc" | "FX");
                self.lib_save = Some(LibSaveDialog {
                    name: self.patch.name.clone(),
                    category: self.patch.category.clone(),
                    kind: if one { LibKind::OneShot } else { LibKind::Instrument },
                    note: self.sample_root().unwrap_or(if self.patch.category == "Kick" { 36 } else { 60 }),
                    vel: 1.0,
                    // son à base de sample : le rendu doit durer tout le sample, sinon il est coupé
                    hold_ms: self.sample_hold_ms().unwrap_or(150.0),
                    normalize: one,
                });
            }
            if let Some(id) = self.forge_target {
                let tname = self.project.tracks.iter().find(|t| t.id == id).map(|t| t.name.clone()).unwrap_or_default();
                ui.separator();
                ui.label(RichText::new(format!("✏ Instrument de la piste « {tname} »")).color(MODC));
                let lib_id = self.project.tracks.iter().find(|t| t.id == id).and_then(|t| match &t.kind {
                    crate::seq::model::TrackKind::Synth { lib_id, .. } => lib_id.clone(),
                    _ => None,
                });
                if let Some(lid) = lib_id {
                    if ui.button("Mettre à jour la bibliothèque").clicked() {
                        if let Some(it) = self.lib.iter().find(|i| i.id == lid).cloned() {
                            match library::update(&it, &self.patch, self.project.bpm) {
                                Ok(()) => self.toast(format!("« {} » mis à jour dans la bibliothèque", it.name)),
                                Err(e) => self.toast(e),
                            }
                        }
                    }
                }
                if ui.button("Détacher").on_hover_text("Continuer à éditer sans modifier la piste").clicked() {
                    self.forge_target = None;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let pk = self.audio.as_ref().map(|a| f32::from_bits(a.shared.forge_peak.swap(0, std::sync::atomic::Ordering::Relaxed))).unwrap_or(0.0);
                widgets::meter(ui, pk, 70.0, 8.0);
                self.pk(ui, IX.master_vol, Some("Volume"));
            });
        });
    }

    /// Durée du sample de l'oscillateur A (s'il joue un sample), en ms.
    fn sample_hold_ms(&self) -> Option<f32> {
        if self.patch.p[params::pid("A.on")] < 0.5 || self.patch.p[params::pid("A.type")] < 0.5 {
            return None;
        }
        let s = self.patch.samples[0].as_ref()?;
        Some((1000.0 * s.data.len() as f32 / s.sr.max(1.0)).clamp(50.0, 10000.0))
    }

    /// Note racine du sample de l'oscillateur A : rendu à cette note = le sample tel quel.
    fn sample_root(&self) -> Option<u8> {
        self.sample_hold_ms()?;
        Some(self.patch.p[params::pid("A.sroot")].round().clamp(0.0, 127.0) as u8)
    }

    pub fn load_patch(&mut self, p: Patch) {
        self.patch = p;
        self.simple = None;
        self.send(Cmd::ForgeAllOff);
    }

    fn osc_panel(&mut self, ui: &mut Ui, o: usize) {
        let oi = IX.osc[o];
        widgets::section(ui, &format!("OSC {}", OSC_NAMES[o]), |ui| {
            ui.set_width(300.0);
            ui.horizontal(|ui| {
                let mut on = self.patch.p[oi.on];
                if widgets::toggle(ui, &mut on, "ON") {
                    self.patch.p[oi.on] = on;
                }
                self.pcombo(ui, oi.type_, 82.0);
                if self.patch.p[oi.type_] < 0.5 {
                    self.table_picker(ui, o);
                } else {
                    let name = self.patch.samples[o].as_ref().map(|s| s.name.clone()).unwrap_or_else(|| "— aucun —".into());
                    if ui.button(format!("🎵 {name}")).on_hover_text("Charger un WAV").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("WAV", &["wav"]).pick_file() {
                            match patch::load_sample(&f) {
                                Ok(s) => {
                                    self.patch.samples[o] = Some(s);
                                    self.patch.sample_refs[o] = Some(f.to_string_lossy().to_string());
                                }
                                Err(e) => self.toast(e),
                            }
                        }
                    }
                }
            });
            self.osc_display(ui, o);
            if self.patch.p[oi.type_] < 0.5 {
                ui.horizontal(|ui| {
                    self.pk(ui, oi.wtpos, None);
                    self.pk(ui, oi.uni, None);
                    self.pk(ui, oi.detune, None);
                    self.pk(ui, oi.blend, None);
                    self.pk(ui, oi.width, None);
                    self.pk(ui, oi.level, None);
                });
                ui.horizontal(|ui| {
                    self.pcombo(ui, oi.warp1, 82.0);
                    self.pk(ui, oi.warp1amt, Some("Warp 1"));
                    self.pcombo(ui, oi.warp2, 82.0);
                    self.pk(ui, oi.warp2amt, Some("Warp 2"));
                });
            } else {
                ui.horizontal(|ui| {
                    self.pk(ui, oi.sstart, None);
                    self.pk(ui, oi.send, None);
                    self.pk(ui, oi.sls, Some("Loop déb."));
                    self.pk(ui, oi.sle, Some("Loop fin"));
                    self.pk(ui, oi.level, None);
                });
                ui.horizontal(|ui| {
                    self.pcombo(ui, oi.sloop, 82.0);
                    self.pcombo(ui, oi.srev, 50.0);
                    self.pint(ui, oi.sroot, "Racine");
                    let r = self.patch.p[oi.sroot] as i32;
                    ui.label(RichText::new(util::note_name(r)).small().color(DIM));
                });
            }
            ui.horizontal(|ui| {
                self.pint(ui, oi.oct, "Oct");
                self.pint(ui, oi.semi, "Semi");
                self.pk(ui, oi.fine, None);
                self.pk(ui, oi.coarse, None);
                self.pk(ui, oi.pan, None);
                self.pk(ui, oi.phase, None);
                self.pk(ui, oi.rand, None);
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sortie").small().color(DIM));
                self.pcombo(ui, oi.route, 80.0);
                let mut s = self.patch.p[oi.smooth];
                if widgets::toggle(ui, &mut s, "Smooth") {
                    self.patch.p[oi.smooth] = s;
                }
                let mut k = self.patch.p[oi.kt];
                if widgets::toggle(ui, &mut k, "Kbd") {
                    self.patch.p[oi.kt] = k;
                }
            });
        });
    }

    fn table_picker(&mut self, ui: &mut Ui, o: usize) {
        let name = self.patch.tables[o].name.clone();
        egui::ComboBox::from_id_salt(("tbl", o)).width(150.0).selected_text(name).show_ui(ui, |ui| {
            ui.label(RichText::new("Intégrées").small().color(DIM));
            for n in BUILTIN_TABLES {
                if ui.selectable_label(false, *n).clicked() {
                    self.patch.tables[o] = patch::builtin_table(n);
                    self.patch.table_refs[o] = TableRef::Builtin(n.to_string());
                }
            }
            ui.separator();
            if ui.button("📁 Importer un WAV…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("WAV", &["wav"]).pick_file() {
                    self.set_table_file(o, &f);
                }
            }
            ui.separator();
            ui.label(RichText::new("Mes wavetables (Documents\\Xfer, lecture seule)").small().color(DIM));
            if self.xfer_tables.is_none() {
                let mut v = Vec::new();
                fn walk(d: &std::path::Path, v: &mut Vec<PathBuf>) {
                    if let Ok(rd) = std::fs::read_dir(d) {
                        for e in rd.flatten() {
                            let p = e.path();
                            if p.is_dir() {
                                walk(&p, v);
                            } else if p.extension().map(|x| x.eq_ignore_ascii_case("wav")).unwrap_or(false) {
                                v.push(p);
                            }
                        }
                    }
                }
                walk(&util::xfer_tables_dir(), &mut v);
                v.sort();
                self.xfer_tables = Some(v);
            }
            ui.add(egui::TextEdit::singleline(&mut self.table_filter).hint_text("filtrer…").desired_width(140.0));
            let filter = self.table_filter.to_lowercase();
            let base = util::xfer_tables_dir();
            let list: Vec<PathBuf> = self.xfer_tables.clone().unwrap_or_default();
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for p in list.iter().filter(|p| filter.is_empty() || p.to_string_lossy().to_lowercase().contains(&filter)) {
                    let rel = p.strip_prefix(&base).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
                    if ui.selectable_label(false, rel.trim_end_matches(".wav")).clicked() {
                        self.set_table_file(o, p);
                    }
                }
                if list.is_empty() {
                    ui.label(RichText::new("Aucune table trouvée dans Documents\\Xfer").small().color(DIM));
                }
            });
        });
    }

    fn set_table_file(&mut self, o: usize, f: &std::path::Path) {
        match patch::file_table(f) {
            Ok(t) => {
                self.patch.tables[o] = t;
                self.patch.table_refs[o] = TableRef::File(f.to_string_lossy().to_string());
            }
            Err(e) => self.toast(format!("Wavetable : {e}")),
        }
    }

    fn osc_display(&mut self, ui: &mut Ui, o: usize) {
        let oi = IX.osc[o];
        let (rect, resp) = ui.allocate_exact_size(vec2(296.0, 74.0), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 16, 21));
        let on = self.patch.p[oi.on] > 0.5;
        if self.patch.p[oi.type_] > 0.5 {
            // forme d'onde du sample + marqueurs
            if let Some(s) = &self.patch.samples[o] {
                let n = s.data.len().max(1);
                let w = rect.width() as usize;
                for x in 0..w {
                    let a = x * n / w;
                    let b = ((x + 1) * n / w).max(a + 1).min(n);
                    let pk = s.data[a..b].iter().fold(0.0f32, |m, v| m.max(v.abs()));
                    let xx = rect.left() + x as f32;
                    p.line_segment([pos2(xx, rect.center().y - pk * 34.0), pos2(xx, rect.center().y + pk * 34.0)], Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.7)));
                }
                for (idx, col) in [(oi.sstart, Color32::GREEN), (oi.send, Color32::RED), (oi.sls, MODC), (oi.sle, MODC)] {
                    let x = rect.left() + self.patch.p[idx] * rect.width();
                    p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, col));
                }
            } else {
                p.text(rect.center(), egui::Align2::CENTER_CENTER, "Charge un sample (WAV)", egui::FontId::proportional(12.0), DIM);
            }
            return;
        }
        let t = self.patch.tables[o].clone();
        let nf = t.num_frames();
        let pos = self.patch.p[oi.wtpos];
        // perspective : quelques frames en arrière-plan
        let layers = nf.min(16);
        let mut buf = Vec::new();
        for li in 0..layers {
            let fpos = if layers > 1 { li as f32 / (layers - 1) as f32 } else { 0.0 };
            t.display_frame(fpos, &mut buf, 96);
            let dx = li as f32 * 3.0;
            let dy = -(li as f32) * 2.2;
            let pts: Vec<_> = buf.iter().enumerate().map(|(i, v)| pos2(rect.left() + 8.0 + dx + i as f32 * 2.3, rect.center().y + 14.0 + dy - v * 18.0)).collect();
            p.add(egui::Shape::line(pts, Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(120, 140, 170, 40))));
        }
        t.display_frame(pos, &mut buf, 128);
        let pts: Vec<_> = buf.iter().enumerate().map(|(i, v)| pos2(rect.left() + 8.0 + i as f32 * (rect.width() - 16.0) / 128.0, rect.center().y - v * 30.0)).collect();
        p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, if on { ACCENT } else { DIM })));
        p.text(rect.right_top() + vec2(-6.0, 4.0), egui::Align2::RIGHT_TOP, format!("{}  {}/{}", t.name, (pos * (nf - 1) as f32).round() as usize + 1, nf), egui::FontId::proportional(10.0), DIM);
        // glisser horizontalement = position dans la table
        if resp.dragged() {
            let d = resp.drag_delta().x / rect.width();
            self.patch.p[oi.wtpos] = (self.patch.p[oi.wtpos] + d).clamp(0.0, 1.0);
        }
    }

    fn sub_panel(&mut self, ui: &mut Ui) {
        widgets::section(ui, "SUB", |ui| {
            ui.horizontal(|ui| {
                let mut on = self.patch.p[IX.sub_on];
                if widgets::toggle(ui, &mut on, "ON") {
                    self.patch.p[IX.sub_on] = on;
                }
                self.pcombo(ui, IX.sub_shape, 80.0);
                self.pcombo(ui, IX.sub_route, 72.0);
            });
            ui.horizontal(|ui| {
                self.pint(ui, IX.sub_oct, "Oct");
                self.pk(ui, IX.sub_level, None);
                self.pk(ui, IX.sub_pan, None);
            });
        });
    }

    fn noise_panel(&mut self, ui: &mut Ui) {
        widgets::section(ui, "BRUIT", |ui| {
            ui.horizontal(|ui| {
                let mut on = self.patch.p[IX.noise_on];
                if widgets::toggle(ui, &mut on, "ON") {
                    self.patch.p[IX.noise_on] = on;
                }
                self.pcombo(ui, IX.noise_type, 80.0);
                self.pcombo(ui, IX.noise_route, 72.0);
            });
            ui.horizontal(|ui| {
                self.pk(ui, IX.noise_level, None);
                self.pk(ui, IX.noise_pitch, None);
                self.pk(ui, IX.noise_pan, None);
                self.pk(ui, IX.noise_width, None);
            });
        });
    }

    fn filter_panel(&mut self, ui: &mut Ui, f: usize) {
        let fi = IX.filt[f];
        widgets::section(ui, &format!("FILTRE {}", f + 1), |ui| {
            ui.set_width(290.0);
            ui.horizontal(|ui| {
                let mut on = self.patch.p[fi.on];
                if widgets::toggle(ui, &mut on, "ON") {
                    self.patch.p[fi.on] = on;
                }
                self.pcombo(ui, fi.type_, 100.0);
                if f == 0 {
                    ui.label(RichText::new("Routage").small().color(DIM));
                    self.pcombo(ui, IX.filt_routing, 80.0);
                }
            });
            // courbe de réponse (glisser = cutoff / résonance)
            let (rect, resp) = ui.allocate_exact_size(vec2(278.0, 60.0), Sense::click_and_drag());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 16, 21));
            let kind = self.patch.p[fi.type_] as usize;
            let cut = self.patch.p[fi.cutoff];
            let res = self.patch.p[fi.res];
            let pts: Vec<_> = (0..=110)
                .map(|i| {
                    let fr = 20.0 * (1000.0f32).powf(i as f32 / 110.0);
                    let db = Filter::response_db(kind, cut, res, fr, 48000.0).clamp(-36.0, 24.0);
                    pos2(rect.left() + rect.width() * i as f32 / 110.0, rect.top() + rect.height() * (1.0 - (db + 36.0) / 60.0))
                })
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, if self.patch.p[fi.on] > 0.5 { ACCENT } else { DIM })));
            if resp.dragged() {
                let d = resp.drag_delta();
                let def = &PARAMS[fi.cutoff];
                let n = (def.value_to_norm(cut) + d.x / rect.width()).clamp(0.0, 1.0);
                self.patch.p[fi.cutoff] = def.norm_to_value(n);
                self.patch.p[fi.res] = (res - d.y / rect.height()).clamp(0.0, 1.0);
            }
            ui.horizontal(|ui| {
                self.pk(ui, fi.cutoff, None);
                self.pk(ui, fi.res, None);
                self.pk(ui, fi.drive, None);
                self.pk(ui, fi.kt, Some("Key"));
                self.pk(ui, fi.mix, None);
                self.pk(ui, fi.level, None);
            });
        });
    }

    fn bottom_panel(&mut self, ui: &mut Ui) {
        widgets::section(ui, "MODULATION", |ui| {
            ui.horizontal_wrapped(|ui| {
                for i in 0..NUM_ENV {
                    if ui.selectable_label(self.bottom == Bottom::Env(i), format!("ENV {}", i + 1)).clicked() {
                        self.bottom = Bottom::Env(i);
                    }
                    src_chip_short(ui, ModSrc::Env(i as u8), self.bottom == Bottom::Env(i));
                }
                ui.separator();
                for i in 0..NUM_LFO {
                    if ui.selectable_label(self.bottom == Bottom::Lfo(i), format!("LFO {}", i + 1)).clicked() {
                        self.bottom = Bottom::Lfo(i);
                    }
                    src_chip_short(ui, ModSrc::Lfo(i as u8), self.bottom == Bottom::Lfo(i));
                }
                ui.separator();
                if ui.selectable_label(self.bottom == Bottom::Matrix, format!("Matrice ({})", self.patch.mods.len())).clicked() {
                    self.bottom = Bottom::Matrix;
                }
                if ui.selectable_label(self.bottom == Bottom::Fx, format!("FX ({})", self.patch.fx.len())).clicked() {
                    self.bottom = Bottom::Fx;
                }
                if ui.selectable_label(self.bottom == Bottom::Voice, "Voix").clicked() {
                    self.bottom = Bottom::Voice;
                }
            });
            ui.separator();
            match self.bottom {
                Bottom::Env(i) => self.env_ui(ui, i),
                Bottom::Lfo(i) => self.lfo_ui(ui, i),
                Bottom::Matrix => self.matrix_ui(ui),
                Bottom::Fx => self.fx_ui(ui),
                Bottom::Voice => self.voice_ui(ui),
            }
        });
    }

    fn env_ui(&mut self, ui: &mut Ui, i: usize) {
        let e = IX.env[i];
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(300.0, 90.0), Sense::hover());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 16, 21));
            let v = |id: usize| self.patch.p[id];
            let seg = |t: f32| 10.0 + 60.0 * (t / 2.0).sqrt().min(1.5);
            let (wd, wa, wh, wdc, ws, wr) = (if v(e.delay) > 0.0 { seg(v(e.delay)) } else { 0.0 }, seg(v(e.attack)), if v(e.hold) > 0.0 { seg(v(e.hold)) } else { 0.0 }, seg(v(e.decay)), 40.0, seg(v(e.release)));
            let total = wd + wa + wh + wdc + ws + wr;
            let sx = (rect.width() - 10.0) / total;
            let y = |l: f32| rect.bottom() - 6.0 - l * (rect.height() - 12.0);
            let mut pts = vec![pos2(rect.left() + 5.0, y(0.0))];
            let mut x = rect.left() + 5.0 + wd * sx;
            pts.push(pos2(x, y(0.0)));
            for k in 1..=16 {
                let t = k as f32 / 16.0;
                pts.push(pos2(x + wa * sx * t, y(shape(t, v(e.acurve)))));
            }
            x += wa * sx;
            x += wh * sx;
            pts.push(pos2(x, y(1.0)));
            let sus = v(e.sustain);
            for k in 1..=16 {
                let t = k as f32 / 16.0;
                pts.push(pos2(x + wdc * sx * t, y(sus + (1.0 - sus) * (1.0 - shape(t, -v(e.dcurve))))));
            }
            x += wdc * sx + ws * sx;
            pts.push(pos2(x, y(sus)));
            for k in 1..=16 {
                let t = k as f32 / 16.0;
                pts.push(pos2(x + wr * sx * t, y(sus * (1.0 - shape(t, -v(e.rcurve))))));
            }
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, MODC)));
            if i == 0 {
                p.text(rect.left_top() + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "ENV 1 = amplitude", egui::FontId::proportional(10.0), DIM);
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    for id in [e.delay, e.attack, e.hold, e.decay, e.sustain, e.release] {
                        self.pk(ui, id, None);
                    }
                });
                ui.horizontal(|ui| {
                    for id in [e.acurve, e.dcurve, e.rcurve] {
                        self.pk(ui, id, None);
                    }
                    let mut r = self.patch.p[e.legato_retrig];
                    if widgets::toggle(ui, &mut r, "Retrig legato") {
                        self.patch.p[e.legato_retrig] = r;
                    }
                });
            });
        });
    }

    fn lfo_ui(&mut self, ui: &mut Ui, i: usize) {
        let l = IX.lfo[i];
        ui.horizontal(|ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(300.0, 90.0), Sense::click_and_drag());
            let p = ui.painter_at(rect);
            p.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(14, 16, 21));
            let shp = self.patch.p[l.shape] as usize;
            let draw = self.patch.lfo_draw[i].clone();
            let pts: Vec<_> = (0..=150)
                .map(|k| {
                    let ph = (k as f32 / 150.0 + self.patch.p[l.phase]).fract();
                    pos2(rect.left() + rect.width() * k as f32 / 150.0, rect.bottom() - 6.0 - lfo_preview(shp, ph, &draw) * (rect.height() - 12.0))
                })
                .collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, MODC)));
            if shp == 9 {
                let n = draw.len();
                for s in 0..n {
                    let x = rect.left() + rect.width() * s as f32 / n as f32;
                    p.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, Color32::from_gray(40)));
                }
                if let Some(pos) = resp.interact_pointer_pos() {
                    if resp.dragged() || resp.clicked() {
                        let s = (((pos.x - rect.left()) / rect.width()) * n as f32).floor().clamp(0.0, n as f32 - 1.0) as usize;
                        let v = (1.0 - (pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
                        self.patch.lfo_draw[i][s] = v;
                    }
                }
                p.text(rect.left_top() + vec2(6.0, 4.0), egui::Align2::LEFT_TOP, "Dessine à la souris", egui::FontId::proportional(10.0), DIM);
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    self.pcombo(ui, l.shape, 110.0);
                    self.pcombo(ui, l.mode, 60.0);
                    ui.label(RichText::new("Sync").small().color(DIM));
                    self.pcombo(ui, l.sync, 64.0);
                    if self.patch.p[l.shape] as usize == 9 {
                        for n in [8usize, 16, 32] {
                            if ui.selectable_label(self.patch.lfo_draw[i].len() == n, format!("{n}")).clicked() {
                                let old = self.patch.lfo_draw[i].clone();
                                self.patch.lfo_draw[i] = (0..n).map(|k| old[k * old.len() / n]).collect();
                            }
                        }
                    }
                });
                ui.horizontal(|ui| {
                    if self.patch.p[l.sync] as usize == 0 {
                        self.pk(ui, l.rate, None);
                    }
                    for id in [l.phase, l.smooth, l.rise, l.delay] {
                        self.pk(ui, id, None);
                    }
                });
            });
        });
    }

    fn matrix_ui(&mut self, ui: &mut Ui) {
        let all = ModSrc::all();
        let mut remove = None;
        let fx_names: Vec<(u32, String, Vec<String>)> = self.patch.fx.iter().map(|f| (f.id, f.kind.label().to_string(), f.kind.params().iter().map(|d| d.label.to_string()).collect())).collect();
        egui::Grid::new("matrix").striped(true).num_columns(8).show(ui, |ui| {
            for h in ["Source", "Destination", "Quantité", "±", "Aux", "Courbe", "Actif", ""] {
                ui.label(RichText::new(h).small().color(DIM));
            }
            ui.end_row();
            for (ri, m) in self.patch.mods.iter_mut().enumerate() {
                egui::ComboBox::from_id_salt(("msrc", ri)).width(90.0).selected_text(m.src.label()).show_ui(ui, |ui| {
                    for s in &all {
                        ui.selectable_value(&mut m.src, *s, s.label());
                    }
                });
                let dst_name = match &m.dst {
                    ModDst::Param(i) => param_name(*i),
                    ModDst::Fx { slot, param } => fx_names.iter().find(|f| f.0 == *slot).map(|f| format!("FX {} · {}", f.1, f.2.get(*param).cloned().unwrap_or_default())).unwrap_or_else(|| "?".into()),
                };
                egui::ComboBox::from_id_salt(("mdst", ri)).width(170.0).selected_text(dst_name).show_ui(ui, |ui| {
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for (pi, d) in PARAMS.iter().enumerate() {
                            if d.curve == params::Curve::Enum || d.id.starts_with("voice.") {
                                continue;
                            }
                            if ui.selectable_label(m.dst == ModDst::Param(pi), param_name(pi)).clicked() {
                                m.dst = ModDst::Param(pi);
                            }
                        }
                        for (id, name, ps) in &fx_names {
                            for (pi, pn) in ps.iter().enumerate() {
                                if ui.selectable_label(false, format!("FX {name} · {pn}")).clicked() {
                                    m.dst = ModDst::Fx { slot: *id, param: pi };
                                }
                            }
                        }
                    });
                });
                ui.add(egui::Slider::new(&mut m.amt, -1.0..=1.0).fixed_decimals(2));
                ui.checkbox(&mut m.bipolar, "");
                let aux_t = m.aux.map(|a| a.label()).unwrap_or_else(|| "—".into());
                egui::ComboBox::from_id_salt(("maux", ri)).width(80.0).selected_text(aux_t).show_ui(ui, |ui| {
                    ui.selectable_value(&mut m.aux, None, "—");
                    for s in &all {
                        ui.selectable_value(&mut m.aux, Some(*s), s.label());
                    }
                });
                ui.add(egui::Slider::new(&mut m.curve, -1.0..=1.0).fixed_decimals(2).show_value(false));
                let mut act = !m.bypass;
                if ui.checkbox(&mut act, "").changed() {
                    m.bypass = !act;
                }
                if ui.small_button("✖").clicked() {
                    remove = Some(ri);
                }
                ui.end_row();
            }
        });
        if let Some(r) = remove {
            self.patch.mods.remove(r);
        }
        ui.horizontal(|ui| {
            if ui.button("➕ Ajouter une ligne").clicked() {
                self.patch.mods.push(ModRow { src: ModSrc::Lfo(0), dst: ModDst::Param(IX.osc[0].wtpos), amt: 0.3, bipolar: false, aux: None, curve: 0.0, bypass: false });
            }
            ui.label(RichText::new("Astuce : glisse une source ⚡ sur n'importe quel knob ; clic droit sur un knob modulé pour régler.").small().color(DIM));
        });
    }

    fn fx_ui(&mut self, ui: &mut Ui) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(220.0);
                let mut action: Option<(usize, i32)> = None;
                let n = self.patch.fx.len();
                for (i, f) in self.patch.fx.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut f.on, "");
                        if ui.selectable_label(self.sel_fx == i, f.kind.label()).clicked() {
                            self.sel_fx = i;
                        }
                        if i > 0 && ui.small_button("⬆").clicked() {
                            action = Some((i, -1));
                        }
                        if i + 1 < n && ui.small_button("⬇").clicked() {
                            action = Some((i, 1));
                        }
                        if ui.small_button("✖").clicked() {
                            action = Some((i, 0));
                        }
                    });
                }
                if let Some((i, d)) = action {
                    if d == 0 {
                        self.patch.fx.remove(i);
                        let id_removed: Vec<u32> = self.patch.mods.iter().filter_map(|m| if let ModDst::Fx { slot, .. } = m.dst { Some(slot) } else { None }).collect();
                        let ids: Vec<u32> = self.patch.fx.iter().map(|f| f.id).collect();
                        self.patch.mods.retain(|m| match m.dst { ModDst::Fx { slot, .. } => ids.contains(&slot), _ => true });
                        let _ = id_removed;
                    } else {
                        let j = (i as i32 + d) as usize;
                        self.patch.fx.swap(i, j);
                        self.sel_fx = j;
                    }
                }
                ui.menu_button("➕ Ajouter un effet", |ui| {
                    for k in FX_ALL {
                        if ui.button(k.label()).clicked() {
                            if self.patch.fx.len() < 16 {
                                let id = self.patch.next_fx_id();
                                self.patch.fx.push(FxSlot::new(k, id));
                                self.sel_fx = self.patch.fx.len() - 1;
                            }
                            ui.close_menu();
                        }
                    }
                });
            });
            ui.separator();
            if let Some(si) = (self.sel_fx < self.patch.fx.len()).then_some(self.sel_fx) {
                let kind = self.patch.fx[si].kind;
                let slot_id = self.patch.fx[si].id;
                ui.vertical(|ui| {
                    ui.label(RichText::new(kind.label()).strong().color(ACCENT));
                    ui.horizontal_wrapped(|ui| {
                        for (pi, d) in kind.params().iter().enumerate() {
                            let mut v = self.patch.fx[si].p[pi];
                            if d.curve == params::Curve::Enum {
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(d.label).small().color(DIM));
                                    if widgets::enum_combo(ui, ("fxe", slot_id, pi), d, &mut v, 90.0) {
                                        self.patch.fx[si].p[pi] = v;
                                    }
                                });
                            } else {
                                let m: f32 = self.patch.mods.iter().filter(|m| !m.bypass && m.dst == ModDst::Fx { slot: slot_id, param: pi }).map(|m| m.amt).sum();
                                let r = widgets::knob(ui, d, &mut v, m, None);
                                if r.changed() {
                                    self.patch.fx[si].p[pi] = v;
                                }
                                if let Some(src) = r.dnd_release_payload::<ModSrc>() {
                                    self.add_mod(*src, ModDst::Fx { slot: slot_id, param: pi });
                                }
                            }
                        }
                    });
                });
            } else {
                ui.label(RichText::new("Aucun effet. Ajoute-en un : Hyper, Distortion, Reverb…").color(DIM));
            }
        });
    }

    fn voice_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.pint(ui, IX.poly, "Polyphonie");
            let mut m = self.patch.p[IX.mono];
            if widgets::toggle(ui, &mut m, "Mono") {
                self.patch.p[IX.mono] = m;
            }
            let mut l = self.patch.p[IX.legato];
            if widgets::toggle(ui, &mut l, "Legato") {
                self.patch.p[IX.legato] = l;
            }
            let mut ac = self.patch.p[IX.anti_click];
            if widgets::toggle(ui, &mut ac, "Anti-clic") {
                self.patch.p[IX.anti_click] = ac;
            }
            self.pk(ui, IX.porta, None);
            self.pcombo(ui, IX.porta_mode, 80.0);
            self.pint(ui, IX.pb_range, "Pitch bend");
            self.pk(ui, IX.vel_amp, None);
            self.pk(ui, IX.tune, None);
        });
    }

    fn keyboard_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(format!("Octave {}", self.octave - 1)).small().color(DIM));
                ui.horizontal(|ui| {
                    if ui.small_button("−").clicked() {
                        self.octave = (self.octave - 1).max(0);
                    }
                    if ui.small_button("+").clicked() {
                        self.octave = (self.octave + 1).min(8);
                    }
                });
                let mw = ui.add(egui::Slider::new(&mut self.mw, 0.0..=1.0).vertical().show_value(false).text("MW"));
                if mw.changed() {
                    self.send(Cmd::ForgeCtl { mw: self.mw, pb: self.pb, at: 0.0 });
                }
            });
            let pbr = ui.add(egui::Slider::new(&mut self.pb, -1.0..=1.0).vertical().show_value(false).text("PB"));
            if pbr.changed() {
                self.send(Cmd::ForgeCtl { mw: self.mw, pb: self.pb, at: 0.0 });
            }
            if pbr.drag_stopped() {
                self.pb = 0.0;
                self.send(Cmd::ForgeCtl { mw: self.mw, pb: 0.0, at: 0.0 });
            }
            let first = (self.octave - 1).max(0) * 12;
            let octs = 5;
            let ww = 18.0;
            let whites: Vec<i32> = (0..octs * 12).filter(|n| ![1, 3, 6, 8, 10].contains(&(n % 12))).collect();
            let (rect, resp) = ui.allocate_exact_size(vec2(whites.len() as f32 * ww, 70.0), Sense::click_and_drag());
            let p = ui.painter_at(rect);
            let mut key_rects: Vec<(i32, Rect, bool)> = Vec::new();
            for (i, n) in whites.iter().enumerate() {
                key_rects.push((first + n, Rect::from_min_size(pos2(rect.left() + i as f32 * ww, rect.top()), vec2(ww - 1.0, 70.0)), false));
            }
            for n in 0..octs * 12 {
                if [1, 3, 6, 8, 10].contains(&(n % 12)) {
                    let wi = whites.iter().position(|w| *w == n - 1).unwrap_or(0);
                    key_rects.push((first + n, Rect::from_min_size(pos2(rect.left() + (wi as f32 + 0.65) * ww, rect.top()), vec2(ww * 0.7, 42.0)), true));
                }
            }
            for (n, r, black) in &key_rects {
                let held = self.held.contains(&(*n as u8));
                let col = if held { ACCENT } else if *black { Color32::from_rgb(20, 22, 26) } else { Color32::from_rgb(225, 228, 235) };
                p.rect_filled(*r, CornerRadius::same(2), col);
                if *n % 12 == 0 && !black {
                    p.text(r.center_bottom() - vec2(0.0, 8.0), egui::Align2::CENTER_CENTER, util::note_name(*n), egui::FontId::proportional(9.0), Color32::from_gray(90));
                }
            }
            // souris : une note à la fois
            let id = Id::new("mouse_note");
            let cur: Option<u8> = ui.data(|d| d.get_temp(id)).flatten();
            let hit = resp.interact_pointer_pos().and_then(|pos| {
                key_rects.iter().rev().filter(|(_, _, b)| *b).chain(key_rects.iter().filter(|(_, _, b)| !*b)).find(|(_, r, _)| r.contains(pos)).map(|(n, _, _)| *n as u8)
            });
            let down = resp.is_pointer_button_down_on();
            let want = if down { hit } else { None };
            if want != cur {
                if let Some(c) = cur {
                    self.play_note(c, false, 0.0);
                }
                if let Some(w) = want {
                    let vel = resp.interact_pointer_pos().map(|p| ((p.y - rect.top()) / 70.0).clamp(0.3, 1.0)).unwrap_or(0.8);
                    self.play_note(w, true, vel);
                }
                ui.data_mut(|d| d.insert_temp(id, want));
            }
            ui.label(RichText::new("Clavier ordi (AZERTY) : Q Z S E D F T G Y H U J K\nW / X : octave").small().color(DIM));
            let _ = TEXT;
        });
    }

    fn lib_save_window(&mut self, ctx: &egui::Context) {
        let mut save = false;
        let mut cancel = false;
        if let Some(d) = self.lib_save.as_mut() {
            egui::Window::new("Enregistrer dans la bibliothèque").collapsible(false).resizable(false).show(ctx, |ui| {
                egui::Grid::new("libsave").num_columns(2).show(ui, |ui| {
                    ui.label("Nom");
                    ui.text_edit_singleline(&mut d.name);
                    ui.end_row();
                    ui.label("Catégorie");
                    egui::ComboBox::from_id_salt("lscat").selected_text(d.category.clone()).show_ui(ui, |ui| {
                        for c in CATEGORIES {
                            ui.selectable_value(&mut d.category, c.to_string(), *c);
                        }
                    });
                    ui.end_row();
                    ui.label("Type");
                    ui.vertical(|ui| {
                        ui.radio_value(&mut d.kind, LibKind::OneShot, "One-shot (sample sur un pad de kit)");
                        ui.radio_value(&mut d.kind, LibKind::Instrument, "Instrument (rejoué note par note par Forge)");
                    });
                    ui.end_row();
                    ui.label("Note");
                    ui.horizontal(|ui| {
                        let mut n = d.note as i32;
                        ui.add(egui::DragValue::new(&mut n).range(0..=127).speed(0.2));
                        d.note = n as u8;
                        ui.label(util::note_name(n));
                    });
                    ui.end_row();
                    ui.label("Vélocité");
                    ui.add(egui::Slider::new(&mut d.vel, 0.05..=1.0));
                    ui.end_row();
                    if d.kind == LibKind::OneShot {
                        ui.label("Maintien");
                        ui.add(egui::Slider::new(&mut d.hold_ms, 10.0..=4000.0).suffix(" ms").logarithmic(true));
                        ui.end_row();
                    }
                    ui.label("Normaliser");
                    ui.checkbox(&mut d.normalize, "−1 dBFS");
                    ui.end_row();
                });
                ui.label(RichText::new("Le son est rendu en WAV 44,1 kHz / 24 bits et le preset est sauvegardé avec.").small().color(DIM));
                ui.horizontal(|ui| {
                    if ui.button("Enregistrer").clicked() && !d.name.trim().is_empty() {
                        save = true;
                    }
                    if ui.button("Annuler").clicked() {
                        cancel = true;
                    }
                });
            });
        }
        if save {
            if let Some(d) = self.lib_save.take() {
                let opt = SaveOptions { name: d.name.trim().to_string(), category: d.category.clone(), kind: d.kind, note: d.note, vel: d.vel, hold_ms: d.hold_ms, normalize: d.normalize, bpm: self.project.bpm };
                match library::save(&self.patch, &opt) {
                    Ok(it) => {
                        self.toast(format!("« {} » ajouté à la bibliothèque ({})", it.name, it.dir.display()));
                        self.refresh_library();
                    }
                    Err(e) => self.toast(format!("Échec : {e}")),
                }
            }
        }
        if cancel {
            self.lib_save = None;
        }
    }
}
