//! Onglet Grid : pistes + mixer (gauche), éditeur de pattern (centre), scènes ou sons (droite).

use crate::app::{App, DragItem, Focus, RollDrag};
use crate::dsp::patch::factory_presets;
use crate::library::{LibKind, LibView};
use crate::params::{Curve, FxType, ParamDef};
use crate::seq::engine::Cmd;
use crate::seq::model::*;
use crate::ui::widgets::{self, ACCENT, DIM, MODC, PANEL, PANEL2};
use crate::util;
use egui::{pos2, vec2, Color32, CornerRadius, Id, Pos2, Rect, RichText, Sense, Stroke, Ui};
use std::sync::atomic::Ordering;

const HINT_ROLL: &str = "Clic : note · Glisser dans le vide : sélection · Glisser une note : déplacer · Bord bas : longueur · Ctrl/Maj+clic : ajouter à la sélection · Clic droit : menu (boucler…) · Suppr, Ctrl+D, Ctrl+C/V, flèches";
const HINT_KIT: &str = "Clic : poser/effacer · Glisser dans le vide : sélection · Ctrl+glisser : peindre · Glisser une sélection : déplacer · Clic droit : menu (boucler…) · Pads : clic = écouter, y déposer un son";
const HINT_GUT: &str = "Numéros de mesure : clic = la mesure · glisser = une zone (au pas de la grille) · clic droit : boucler";
const HINT_VEL: &str = "Glisser : vélocité des notes sélectionnées (sans sélection : des notes sous la souris)";
const HINT_TRACK: &str = "Clic : sélectionner · Double-clic ou F2 : renommer · Clic droit : menu · Glisser la bande de couleur : réordonner · Suppr · Ctrl+D · flèches haut/bas";
const HINT_SCENE: &str = "Clic : lancer · Clic sur une bande de piste : pattern suivant · Glisser : réordonner · Double-clic ou F2 : renommer · Clic droit : menu · Suppr · Ctrl+D";
const HINT_SOUNDS: &str = "Clic : écouter · Glisser sur une rangée de pad, une piste ou la zone « nouvelle piste » · Clic droit : menu";

/// largeur d'une touche du piano roll (px)
const KEY_W_MIN: f32 = 6.0;
const KEY_W_MAX: f32 = 36.0;
const KEY_W_DEF: f32 = 18.0;

/// Géométrie de l'éditeur vertical : le temps descend, les colonnes sont les pads ou les notes.
#[derive(Clone, Copy)]
struct VGeo {
    body: Rect,
    /// tick affiché en haut
    t0: f32,
    /// pixels par tick
    ppt: f32,
    /// largeur d'une colonne
    cw: f32,
    /// première colonne affichée
    c0: i32,
}
impl VGeo {
    fn y(&self, t: i64) -> f32 {
        self.body.top() + (t as f32 - self.t0) * self.ppt
    }
    fn tick(&self, y: f32) -> f32 {
        self.t0 + (y - self.body.top()) / self.ppt
    }
    fn x(&self, c: i32) -> f32 {
        self.body.left() + (c - self.c0) as f32 * self.cw
    }
    fn col(&self, x: f32) -> i32 {
        ((x - self.body.left()) / self.cw).floor() as i32 + self.c0
    }
}

fn pdef(label: &'static str, min: f32, max: f32, def: f32, curve: Curve, unit: &'static str) -> ParamDef {
    ParamDef { id: String::new(), label, min, max, def, curve, options: &[], unit }
}
/// Couleur de la k-ième courbe d'automation d'un clip.
fn lane_color(k: usize) -> Color32 {
    const C: [Color32; 6] = [MODC, Color32::from_rgb(255, 200, 70), Color32::from_rgb(90, 220, 160), Color32::from_rgb(255, 120, 170), Color32::from_rgb(120, 190, 255), Color32::from_rgb(230, 230, 230)];
    C[k % C.len()]
}

fn col(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}
/// Poignée de glisser (bande colorée avec 3 traits).
fn grip(ui: &mut Ui, c: Color32, h: f32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(8.0, h), Sense::drag());
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(2), c);
    for k in -1..=1 {
        let y = r.center().y + k as f32 * 3.0;
        p.line_segment([pos2(r.left() + 2.0, y), pos2(r.right() - 2.0, y)], Stroke::new(1.0_f32, Color32::from_black_alpha(120)));
    }
    resp
}
/// Insertion avant (`false`) ou après (`true`) la carte survolée.
fn drop_after(resp: &egui::Response) -> bool {
    resp.ctx.pointer_latest_pos().map(|p| p.y > resp.rect.center().y).unwrap_or(false)
}
fn drop_line(ui: &Ui, resp: &egui::Response, after: bool) {
    let y = if after { resp.rect.bottom() + 1.0 } else { resp.rect.top() - 1.0 };
    ui.painter().line_segment([pos2(resp.rect.left(), y), pos2(resp.rect.right(), y)], Stroke::new(2.0_f32, ACCENT));
}
fn scene_menu(ui: &mut Ui, s: &mut Scene, si: usize, act: &mut Option<(usize, &'static str)>) {
    if ui.button("▶ Lancer").clicked() {
        *act = Some((si, "play"));
        ui.close_menu();
    }
    if ui.add(egui::Button::new("Renommer").shortcut_text("F2")).clicked() {
        *act = Some((si, "rename"));
        ui.close_menu();
    }
    ui.checkbox(&mut s.hold, "🔁 Boucler cette scène").on_hover_text("Même en mode Morceau, la scène tourne jusqu'à ⏭ (Page suiv.)");
    let lt = s.bars.map(|b| format!("{b} mes.")).unwrap_or_else(|| "Auto".into());
    ui.label(format!("Longueur : {lt}"));
    ui.horizontal(|ui| {
        if ui.selectable_label(s.bars.is_none(), "Auto").clicked() {
            s.bars = None;
        }
        for b in [1u32, 2, 4, 8, 16] {
            if ui.selectable_label(s.bars == Some(b), b.to_string()).clicked() {
                s.bars = Some(b);
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Début : mesure");
        let mut n = s.start + 1;
        if ui.add(egui::DragValue::new(&mut n).range(1..=128)).on_hover_text("La scène lit ses patterns à partir de cette mesure (ex. 1 mesure qui commence à la 8)").changed() {
            s.start = n - 1;
        }
    });
    ui.horizontal(|ui| {
        ui.label("Autre :");
        let mut n = s.bars.unwrap_or(4);
        if ui.add(egui::DragValue::new(&mut n).range(1..=128).suffix(" mes.")).on_hover_text("Nombre de mesures au choix (glisser ou double-clic pour taper)").changed() {
            s.bars = Some(n);
        }
    });
    ui.separator();
    if ui.add(egui::Button::new("Dupliquer").shortcut_text("Ctrl+D")).clicked() {
        *act = Some((si, "dup"));
        ui.close_menu();
    }
    if ui.button("Vers la gauche").clicked() {
        *act = Some((si, "up"));
        ui.close_menu();
    }
    if ui.button("Vers la droite").clicked() {
        *act = Some((si, "down"));
        ui.close_menu();
    }
    if ui.add(egui::Button::new("🗑 Supprimer").shortcut_text("Suppr")).clicked() {
        *act = Some((si, "del"));
        ui.close_menu();
    }
}

impl App {
    pub fn key_width(&self) -> f32 {
        if self.settings.key_w <= 0.0 { KEY_W_DEF } else { self.settings.key_w.clamp(KEY_W_MIN, KEY_W_MAX) }
    }

    pub fn grid_ui(&mut self, ui: &mut Ui) {
        if self.sel_track >= self.project.tracks.len() {
            self.sel_track = self.project.tracks.len().saturating_sub(1);
        }
        if self.settings.tracks_folded {
            egui::SidePanel::left("tracks_folded").resizable(false).exact_width(40.0).frame(egui::Frame::new().fill(PANEL).inner_margin(3.0)).show_inside(ui, |ui| self.tracks_rail(ui));
        } else {
            egui::SidePanel::left("tracks").resizable(false).exact_width(290.0).frame(egui::Frame::new().fill(PANEL).inner_margin(6.0)).show_inside(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("trk").show(ui, |ui| self.tracks_ui(ui));
            });
        }
        egui::TopBottomPanel::bottom("scenes").resizable(false).exact_height(128.0).frame(egui::Frame::new().fill(PANEL).inner_margin(6.0)).show_inside(ui, |ui| self.scenes_ui(ui));
        if self.sounds_open {
            egui::SidePanel::right("sounds").resizable(false).exact_width(230.0).frame(egui::Frame::new().fill(PANEL).inner_margin(6.0)).show_inside(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("📚 SONS").strong().color(ACCENT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✖").on_hover_text("Replier le panneau des sons").clicked() {
                            self.sounds_open = false;
                        }
                    });
                });
                egui::ScrollArea::vertical().id_salt("snd").show(ui, |ui| self.sounds_ui(ui));
            });
        } else {
            egui::SidePanel::right("sounds_closed").resizable(false).exact_width(30.0).frame(egui::Frame::new().fill(PANEL).inner_margin(3.0)).show_inside(ui, |ui| {
                if ui.add(egui::Button::new(RichText::new("📚").size(16.0)).min_size(vec2(24.0, 28.0))).on_hover_text("Sons de la bibliothèque, à glisser sur un pad ou une piste").clicked() {
                    self.sounds_open = true;
                }
            });
        }
        egui::CentralPanel::default().frame(egui::Frame::new().inner_margin(6.0)).show_inside(ui, |ui| {
            // une piste a pu être supprimée pendant cette image
            self.sel_track = self.sel_track.min(self.project.tracks.len().saturating_sub(1));
            if self.project.tracks.is_empty() {
                ui.label(RichText::new("Aucune piste. Ajoute un kit ou un synthé à gauche, ou glisse un son depuis le panneau 📚 SONS.").color(DIM));
                return;
            }
            self.pattern_editor(ui);
        });
    }

    /// Rail des pistes replié : une pastille par piste.
    fn tracks_rail(&mut self, ui: &mut Ui) {
        if ui.add(egui::Button::new("▶").min_size(vec2(32.0, 24.0))).on_hover_text("Déplier les pistes et le mixer").clicked() {
            self.settings.tracks_folded = false;
            self.settings.save();
        }
        ui.add_space(4.0);
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt("trk_rail").show(ui, |ui| {
            for (ti, t) in self.project.tracks.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(32.0, 28.0), Sense::click());
                let c = col(t.color);
                let cur = ti == self.sel_track;
                ui.painter().rect_filled(r, CornerRadius::same(4), if cur { c.gamma_multiply(0.55) } else { PANEL2 });
                ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(4.0, r.height())), CornerRadius::same(2), c);
                let ini: String = t.name.chars().filter(|ch| !ch.is_whitespace()).take(2).collect();
                ui.painter().text(r.center() + vec2(2.0, 0.0), egui::Align2::CENTER_CENTER, ini, egui::FontId::proportional(11.0), if t.mute { DIM } else { widgets::TEXT });
                if resp.on_hover_text(&t.name).clicked() {
                    pick = Some(ti);
                }
            }
        });
        if let Some(ti) = pick {
            self.select_track(ti);
            self.focus = Focus::Tracks;
        }
    }

    fn tracks_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.small_button("◀").on_hover_text("Replier les pistes et le mixer (plus de place pour l'éditeur)").clicked() {
                self.settings.tracks_folded = true;
                self.settings.save();
            }
            ui.label(RichText::new("PISTES").strong().color(ACCENT));
            ui.menu_button("➕ Piste", |ui| {
                if ui.button("🔊 Kit (8 pads)").clicked() {
                    if self.project.tracks.len() < MAX_TRACKS {
                        let n = format!("Kit {}", self.project.tracks.len() + 1);
                        self.project.new_track(true, &n, None);
                        self.select_track(self.project.tracks.len() - 1);
                    }
                    ui.close_menu();
                }
                if ui.button("🔀 Bus de groupe").on_hover_text("Reçoit des pistes (choisies par leur « Sortie ») : effets, volume, mute et solo communs").clicked() {
                    if self.project.tracks.len() < MAX_TRACKS {
                        let n = format!("Bus {}", self.project.tracks.iter().filter(|t| t.is_bus()).count() + 1);
                        self.project.new_bus(&n);
                        self.select_track(self.project.tracks.len() - 1);
                    } else {
                        self.toast("16 pistes maximum");
                    }
                    ui.close_menu();
                }
                ui.separator();
                ui.label(RichText::new("Depuis la bibliothèque (instrument = synthé, one-shot = piste à lui seul)").small().color(DIM));
                let mut pick = None;
                for cat in crate::library::CATEGORIES {
                    let idx: Vec<usize> = (0..self.lib.len()).filter(|&i| {
                        let c = self.lib[i].category.as_str();
                        c == *cat || (*cat == "Autre" && !crate::library::CATEGORIES.contains(&c))
                    }).collect();
                    if idx.is_empty() {
                        continue;
                    }
                    // la sélection (essentiels + favoris) d'abord, le reste replié
                    let (top, rest): (Vec<usize>, Vec<usize>) = idx.into_iter().partition(|&i| self.lib[i].essential || self.lib[i].fav);
                    ui.menu_button(format!("{cat} ({})", top.len() + rest.len()), |ui| {
                        let lib = &self.lib;
                        let mut item = |ui: &mut Ui, i: usize| {
                            let it = &lib[i];
                            let icon = if it.kind == LibKind::Instrument { "🎹" } else { "🔊" };
                            if ui.button(format!("{icon} {}", it.name)).clicked() {
                                pick = Some(i);
                                ui.close_menu();
                            }
                        };
                        for &i in &top {
                            item(ui, i);
                        }
                        if !rest.is_empty() {
                            let label = if top.is_empty() { format!("Tous ({})", rest.len()) } else { format!("Autres ({})…", rest.len()) };
                            ui.menu_button(label, |ui| {
                                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                    for &i in &rest {
                                        item(ui, i);
                                    }
                                });
                            });
                        }
                    });
                }
                if self.lib.is_empty() {
                    ui.label(RichText::new("Bibliothèque vide").small().color(DIM));
                }
                let mut pick_smp = None;
                if !self.lib.is_empty() {
                    ui.menu_button("🎵 Sample mélodique (n'importe quel son)", |ui| {
                        for cat in crate::library::CATEGORIES {
                            let idx: Vec<usize> = (0..self.lib.len()).filter(|&i| {
                                let c = self.lib[i].category.as_str();
                                c == *cat || (*cat == "Autre" && !crate::library::CATEGORIES.contains(&c))
                            }).collect();
                            if idx.is_empty() {
                                continue;
                            }
                            ui.menu_button(format!("{cat} ({})", idx.len()), |ui| {
                                egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                                    for i in idx {
                                        if ui.button(format!("🎵 {}", self.lib[i].name)).clicked() {
                                            pick_smp = Some(i);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                        }
                    });
                }
                if let Some(i) = pick {
                    self.lib_new_track(i);
                }
                if let Some(i) = pick_smp {
                    self.lib_new_sampler(i);
                }
                ui.separator();
                ui.label(RichText::new("Synthé d'usine").small().color(DIM));
                for p in factory_presets() {
                    if ui.button(format!("🎹 {}", p.name)).clicked() {
                        self.add_synth_track_from(&p.name, p.to_file(), None);
                        ui.close_menu();
                    }
                }
                if ui.button("🎹 Patch actuel de Forge").clicked() {
                    let f = self.patch.to_file();
                    let n = self.patch.name.clone();
                    self.add_synth_track_from(&n, f, None);
                    ui.close_menu();
                }
            });
        });
        ui.add_space(4.0);
        let any_solo = self.project.tracks.iter().any(|t| t.solo);
        let dragging = egui::DragAndDrop::payload::<DragItem>(ui.ctx()).map(|d| *d);
        let mut action: Option<(usize, &str)> = None;
        let mut moved: Option<(usize, usize)> = None;
        let mut lib_drop: Option<(usize, usize)> = None;
        let ntr = self.project.tracks.len();
        for ti in 0..ntr {
            let sel = ti == self.sel_track && self.focus == Focus::Tracks;
            let cur = ti == self.sel_track;
            let peak = self.peaks.get(ti).copied().unwrap_or(0.0);
            let renaming = matches!(&self.rename_track, Some((i, _)) if *i == ti);
            let mut rename_done = false;
            let t = &mut self.project.tracks[ti];
            let rename = &mut self.rename_track;
            let stroke = if sel { Stroke::new(1.5_f32, col(t.color)) } else if cur { Stroke::new(1.0_f32, col(t.color).gamma_multiply(0.6)) } else { Stroke::NONE };
            let frame = egui::Frame::new().fill(if cur { PANEL2 } else { PANEL }).corner_radius(CornerRadius::same(4)).inner_margin(4.0).stroke(stroke);
            let card = ui
                .scope_builder(egui::UiBuilder::new().sense(Sense::click()), |ui| {
                    frame.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let g = grip(ui, col(t.color), 18.0);
                            g.dnd_set_drag_payload(DragItem::Track(ti));
                            g.on_hover_text("Glisser pour réordonner");
                            let icon = t.icon();
                            if renaming {
                                if let Some((_, s)) = rename {
                                    let r = ui.add(egui::TextEdit::singleline(s).desired_width(140.0));
                                    if r.lost_focus() {
                                        rename_done = true;
                                    }
                                    r.request_focus();
                                }
                            } else {
                                let dim = (any_solo && !t.solo) || t.mute;
                                ui.add(egui::Label::new(RichText::new(format!("{icon} {}", t.name)).color(if dim { DIM } else { widgets::TEXT })).selectable(false));
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                widgets::meter(ui, peak, 40.0, 6.0);
                                if ui.selectable_label(t.solo, RichText::new("S").small()).on_hover_text("Solo").clicked() {
                                    t.solo = !t.solo;
                                }
                                if ui.selectable_label(t.mute, RichText::new("M").small()).on_hover_text("Muet").clicked() {
                                    t.mute = !t.mute;
                                }
                            });
                        });
                    });
                })
                .response;
            if rename_done {
                if let Some((i, s)) = self.rename_track.take() {
                    let s = s.trim().to_string();
                    if !s.is_empty() {
                        if let Some(t) = self.project.tracks.get_mut(i) {
                            t.name = s;
                        }
                    }
                }
            }
            if card.hovered() {
                self.set_hint(HINT_TRACK);
            }
            if card.clicked() {
                action = Some((ti, "select"));
            }
            if card.double_clicked() {
                action = Some((ti, "rename"));
            }
            if card.secondary_clicked() {
                self.focus = Focus::Tracks;
            }
            card.context_menu(|ui| {
                let t = &mut self.project.tracks[ti];
                ui.label(RichText::new(&t.name).strong().color(col(t.color)));
                if ui.add(egui::Button::new("Renommer").shortcut_text("F2")).clicked() {
                    action = Some((ti, "rename"));
                    ui.close_menu();
                }
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Couleur").small().color(DIM));
                    for c in COLORS {
                        let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
                        ui.painter().rect_filled(r, CornerRadius::same(3), col(c));
                        if t.color == c {
                            ui.painter().rect_stroke(r, CornerRadius::same(3), Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Outside);
                        }
                        if resp.clicked() {
                            t.color = c;
                        }
                    }
                });
                if t.is_synth() && ui.button("🎹 Ouvrir dans Forge").clicked() {
                    action = Some((ti, "forge"));
                    ui.close_menu();
                }
                ui.separator();
                if ui.add(egui::Button::new("Dupliquer").shortcut_text("Ctrl+D")).clicked() {
                    action = Some((ti, "dup"));
                    ui.close_menu();
                }
                if ti > 0 && ui.button("⬆ Monter").clicked() {
                    action = Some((ti, "up"));
                    ui.close_menu();
                }
                if ti + 1 < ntr && ui.button("⬇ Descendre").clicked() {
                    action = Some((ti, "down"));
                    ui.close_menu();
                }
                if ui.add(egui::Button::new("🗑 Supprimer").shortcut_text("Suppr")).clicked() {
                    action = Some((ti, "del"));
                    ui.close_menu();
                }
            });
            // glisser-déposer : réordonner, ou déposer un son
            match dragging {
                Some(DragItem::Track(from)) if card.dnd_hover_payload::<DragItem>().is_some() && from != ti => drop_line(ui, &card, drop_after(&card)),
                Some(DragItem::Lib(_)) if card.dnd_hover_payload::<DragItem>().is_some() => {
                    ui.painter().rect_stroke(card.rect, CornerRadius::same(4), Stroke::new(1.5_f32, ACCENT), egui::StrokeKind::Inside);
                }
                _ => {}
            }
            if let Some(d) = card.dnd_release_payload::<DragItem>() {
                match *d {
                    DragItem::Track(from) if from != ti => moved = Some((from, if drop_after(&card) { ti + 1 } else { ti })),
                    DragItem::Lib(i) => lib_drop = Some((i, ti)),
                    _ => {}
                }
            }
        }
        // zone « nouvelle piste » pendant qu'on glisse un son
        if let Some(DragItem::Lib(_)) = dragging {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
            let hot = resp.dnd_hover_payload::<DragItem>().is_some();
            ui.painter().rect_stroke(r, CornerRadius::same(4), Stroke::new(if hot { 2.0_f32 } else { 1.0_f32 }, if hot { ACCENT } else { DIM }), egui::StrokeKind::Inside);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "➕ Déposer ici : nouvelle piste", egui::FontId::proportional(12.0), if hot { ACCENT } else { DIM });
            if let Some(d) = resp.dnd_release_payload::<DragItem>() {
                if let DragItem::Lib(i) = *d {
                    self.lib_new_track(i);
                    self.focus = Focus::Tracks;
                }
            }
        }
        if let Some((from, to)) = moved {
            self.move_track(from, to);
        }
        if let Some((i, ti)) = lib_drop {
            self.lib_on_track(i, ti);
        }
        if let Some((ti, a)) = action {
            match a {
                "select" => {
                    self.select_track(ti);
                    self.focus = Focus::Tracks;
                }
                "rename" => {
                    self.focus = Focus::Tracks;
                    self.rename_track = self.project.tracks.get(ti).map(|t| (ti, t.name.clone()));
                }
                "forge" => {
                    let id = self.project.tracks[ti].id;
                    self.edit_track_in_forge(id);
                }
                "dup" => self.duplicate_track(ti),
                "up" => self.move_track(ti, ti - 1),
                "down" => self.move_track(ti, ti + 2),
                "del" => self.delete_track(ti),
                _ => {}
            }
        }
        ui.add_space(8.0);
        self.mixer_ui(ui);
        ui.add_space(8.0);
        widgets::section(ui, "RETOURS & MASTER", |ui| {
            ui.horizontal(|ui| {
                let d = pdef("Retour A", -60.0, 6.0, 0.0, Curve::Lin, "dB");
                let mut v = self.project.ret_a_db;
                if widgets::knob(ui, &d, &mut v, 0.0, Some("Reverb")).changed() {
                    self.project.ret_a_db = v;
                }
                let mut v = self.project.ret_b_db;
                if widgets::knob(ui, &d, &mut v, 0.0, Some("Delay")).changed() {
                    self.project.ret_b_db = v;
                }
                let mut v = self.project.master_db;
                if widgets::knob(ui, &pdef("Master", -60.0, 6.0, 0.0, Curve::Lin, "dB"), &mut v, 0.0, Some("Master")).changed() {
                    self.project.master_db = v;
                }
            });
            // limiteur sur une 2e ligne : le rail des pistes fait 290 px
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let mut on = if self.project.master_limit { 1.0 } else { 0.0 };
                    if widgets::toggle(ui, &mut on, "Limiteur") {
                        self.project.master_limit = on > 0.5;
                    }
                    ui.label(RichText::new("crêtes réelles").small().color(DIM));
                });
                let mut v = self.project.master_ceiling_db;
                if widgets::knob(ui, &pdef("Plafond", -12.0, 0.0, -1.0, Curve::Lin, "dBTP"), &mut v, 0.0, Some("Plafond")).changed() {
                    self.project.master_ceiling_db = v;
                }
            });
            // réglages rapides des retours
            for (label, list) in [("Reverb", 0usize), ("Delay", 1usize)] {
                let fx = if list == 0 { &mut self.project.return_a } else { &mut self.project.return_b };
                if let Some(w) = fx.first_mut() {
                    let kind = w.0.kind;
                    ui.collapsing(format!("{label} — réglages"), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for d in kind.params() {
                                let mut v = *w.0.p.get(&d.id).unwrap_or(&d.def);
                                if d.curve == Curve::Enum {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new(d.label).small().color(DIM));
                                        if widgets::enum_combo(ui, ("ret", list, d.id.clone()), d, &mut v, 80.0) {
                                            w.0.p.insert(d.id.clone(), v);
                                        }
                                    });
                                } else if widgets::knob(ui, d, &mut v, 0.0, None).changed() {
                                    w.0.p.insert(d.id.clone(), v);
                                }
                            }
                        });
                    });
                }
            }
        });
    }

    fn mixer_ui(&mut self, ui: &mut Ui) {
        let ti = self.sel_track;
        let ids: Vec<(u32, String)> = self.project.tracks.iter().map(|t| (t.id, t.name.clone())).collect();
        // bus où cette piste peut sortir sans boucle
        let outs: Vec<(u32, String)> = self.project.tracks.iter().filter(|b| b.is_bus() && self.project.can_route(ti, b.id)).map(|b| (b.id, b.name.clone())).collect();
        let is_bus = self.project.tracks.get(ti).is_some_and(|t| t.is_bus());
        let Some(t) = self.project.tracks.get_mut(ti) else { return };
        let mut forge = false;
        let mut automate: Option<AutoTarget> = None;
        // clic droit sur un bouton : créer sa lane d'automation dans le pattern affiché
        // (un bus n'a pas de grille où dessiner l'automation)
        let auto_menu = |r: &egui::Response, tgt: AutoTarget, automate: &mut Option<AutoTarget>| {
            if is_bus {
                return;
            }
            r.context_menu(|ui| {
                if ui.button("📈 Automatiser (clip de la scène)").clicked() {
                    *automate = Some(tgt);
                    ui.close_menu();
                }
            });
        };
        widgets::section(ui, &format!("MIXER — {}", t.name), |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Sortie").small().color(DIM)).on_hover_text("Master, ou un bus de groupe (➕ Piste → Bus de groupe)");
                let cur = t.out.and_then(|id| outs.iter().find(|x| x.0 == id)).map(|x| format!("🔀 {}", x.1)).unwrap_or_else(|| "Master".into());
                egui::ComboBox::from_id_salt("out").width(130.0).selected_text(cur).show_ui(ui, |ui| {
                    ui.selectable_value(&mut t.out, None, "Master");
                    for (id, n) in &outs {
                        ui.selectable_value(&mut t.out, Some(*id), format!("🔀 {n}"));
                    }
                });
            });
            ui.horizontal(|ui| {
                let r = ui.add(egui::Slider::new(&mut t.vol_db, -60.0..=6.0).suffix(" dB").text("Vol"));
                auto_menu(&r, AutoTarget::Volume, &mut automate);
            });
            ui.horizontal(|ui| {
                let mut v = t.pan;
                let r = widgets::knob(ui, &pdef("Pan", -1.0, 1.0, 0.0, Curve::Lin, ""), &mut v, 0.0, None);
                if r.changed() {
                    t.pan = v;
                }
                auto_menu(&r, AutoTarget::Pan, &mut automate);
                let mut v = t.send_a;
                let r = widgets::knob(ui, &pdef("Send A", 0.0, 1.0, 0.0, Curve::Lin, ""), &mut v, 0.0, Some("Reverb"));
                if r.changed() {
                    t.send_a = v;
                }
                auto_menu(&r, AutoTarget::SendA, &mut automate);
                let mut v = t.send_b;
                let r = widgets::knob(ui, &pdef("Send B", 0.0, 1.0, 0.0, Curve::Lin, ""), &mut v, 0.0, Some("Delay"));
                if r.changed() {
                    t.send_b = v;
                }
                auto_menu(&r, AutoTarget::SendB, &mut automate);
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Ducker (notes)").small().color(DIM)).on_hover_text("Baisse le volume de cette piste à chaque note de la piste choisie (enveloppe). Pour écouter le vrai signal : EFFETS → Ducker (sidechain)");
                let cur = t.sc_source.and_then(|id| ids.iter().find(|x| x.0 == id)).map(|x| x.1.clone()).unwrap_or_else(|| "—".into());
                egui::ComboBox::from_id_salt("sc").width(90.0).selected_text(cur).show_ui(ui, |ui| {
                    ui.selectable_value(&mut t.sc_source, None, "—");
                    for (id, n) in &ids {
                        if *id != t.id {
                            ui.selectable_value(&mut t.sc_source, Some(*id), n);
                        }
                    }
                });
            });
            if t.sc_source.is_some() {
                ui.horizontal(|ui| {
                    let mut v = t.sc_amount;
                    let r = widgets::knob(ui, &pdef("Quantité", 0.0, 1.0, 0.6, Curve::Lin, ""), &mut v, 0.0, None);
                    if r.changed() {
                        t.sc_amount = v;
                    }
                    auto_menu(&r, AutoTarget::Duck, &mut automate);
                    let mut v = t.sc_release;
                    if widgets::knob(ui, &pdef("Release", 0.02, 1.0, 0.18, Curve::Log, "s"), &mut v, 0.0, None).changed() {
                        t.sc_release = v;
                    }
                });
            }
            if t.is_synth() && ui.button("🎹 Éditer l'instrument dans Forge").clicked() {
                forge = true;
            }
        });
        ui.add_space(8.0);
        let lanes: Vec<AutoTarget> = t.autos.get(self.sel_auto).map(|c| c.lanes.iter().map(|l| l.target).collect()).unwrap_or_default();
        let sel_insert = &mut self.sel_insert;
        widgets::section(ui, "EFFETS", |ui| {
            // chaîne : ordre de traitement de haut en bas
            let n = t.inserts.len();
            if *sel_insert >= n {
                *sel_insert = n.saturating_sub(1);
            }
            let mut action: Option<(usize, i32)> = None;
            for (i, w) in t.inserts.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.0.on, "").on_hover_text("Allumer / éteindre");
                    let key = w.0.key.and_then(|k| ids.iter().find(|x| x.0 == k)).map(|x| format!(" ◀ {}", x.1)).unwrap_or_default();
                    let txt = RichText::new(format!("{}. {}{key}", i + 1, w.0.kind.label())).color(if w.0.on { ACCENT } else { DIM });
                    if ui.selectable_label(*sel_insert == i, txt).clicked() {
                        *sel_insert = i;
                    }
                    if i > 0 && ui.small_button("⬆").on_hover_text("Monter dans la chaîne").clicked() {
                        action = Some((i, -1));
                    }
                    if i + 1 < n && ui.small_button("⬇").on_hover_text("Descendre dans la chaîne").clicked() {
                        action = Some((i, 1));
                    }
                    if ui.small_button("✖").on_hover_text("Retirer").clicked() {
                        action = Some((i, 0));
                    }
                });
            }
            if let Some((i, d)) = action {
                if d == 0 {
                    let id = t.inserts.remove(i).0.id;
                    // ses lanes d'automation disparaissent avec lui
                    for c in t.autos.iter_mut() {
                        c.lanes.retain(|l| !matches!(l.target, AutoTarget::Insert(x, _) if x == id));
                    }
                    *sel_insert = (*sel_insert).min(t.inserts.len().saturating_sub(1));
                } else {
                    let j = (i as i32 + d) as usize;
                    t.inserts.swap(i, j);
                    *sel_insert = j;
                }
            }
            if t.inserts.len() < MAX_INSERTS {
                ui.menu_button("➕ Ajouter un effet", |ui| {
                    ui.label(RichText::new("Simples").small().color(DIM));
                    let mut pick = None;
                    for k in crate::params::TRACK_FX_SIMPLE {
                        if ui.button(k.label()).clicked() {
                            pick = Some(k);
                        }
                    }
                    let mut ducker = false;
                    if ui.button("Ducker (sidechain)").on_hover_text("Comp sidechain réglé pour pomper : seuil bas, ratio 20, release 180 ms").clicked() {
                        pick = Some(FxType::TrackScComp);
                        ducker = true;
                    }
                    ui.separator();
                    ui.label(RichText::new("Effets de Forge").small().color(DIM));
                    for k in crate::params::FX_ALL {
                        if ui.button(k.label()).clicked() {
                            pick = Some(k);
                        }
                    }
                    if let Some(k) = pick {
                        let vals: &[(&str, f32)] = if ducker { &[("threshold", -40.0), ("ratio", 20.0), ("attack", 0.5), ("release", 180.0)] } else { &[] };
                        t.add_insert(k, vals);
                        *sel_insert = t.inserts.len() - 1;
                        ui.close_menu();
                    }
                });
            } else {
                ui.label(RichText::new(format!("{MAX_INSERTS} effets au plus")).small().color(DIM));
            }
            // réglages de l'effet sélectionné
            if let Some(w) = t.inserts.get_mut(*sel_insert) {
                let (kind, id) = (w.0.kind, w.0.id);
                ui.add_space(4.0);
                if kind == FxType::TrackScComp {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Clé").small().color(DIM)).on_hover_text("Piste écoutée (sa chaîne d'effets, avant son volume) ; « — » = la piste elle-même");
                        let cur = w.0.key.and_then(|k| ids.iter().find(|x| x.0 == k)).map(|x| x.1.clone()).unwrap_or_else(|| "—".into());
                        egui::ComboBox::from_id_salt(("key", id)).width(130.0).selected_text(cur).show_ui(ui, |ui| {
                            ui.selectable_value(&mut w.0.key, None, "—");
                            for (k, n) in &ids {
                                if *k != t.id {
                                    ui.selectable_value(&mut w.0.key, Some(*k), n);
                                }
                            }
                        });
                    });
                    if w.0.key.is_none() {
                        ui.label(RichText::new("Choisis la piste écoutée (ex. le kick)").small().color(DIM));
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    for (pi, d) in kind.params().iter().enumerate() {
                        let mut v = *w.0.p.get(&d.id).unwrap_or(&d.def);
                        if d.curve == Curve::Enum {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(d.label).small().color(DIM));
                                if widgets::enum_combo(ui, ("ins", id, d.id.clone()), d, &mut v, 80.0) {
                                    w.0.p.insert(d.id.clone(), v);
                                }
                            });
                            continue;
                        }
                        let tgt = AutoTarget::Insert(id, pi as u8);
                        let label = if lanes.contains(&tgt) { format!("{} (A)", d.label) } else { d.label.to_string() };
                        let r = widgets::knob(ui, d, &mut v, 0.0, Some(&label));
                        if r.changed() {
                            w.0.p.insert(d.id.clone(), v);
                        }
                        auto_menu(&r, tgt, &mut automate);
                    }
                });
            }
            if is_bus {
                ui.label(RichText::new("Automation d'un bus : pas encore possible").small().color(DIM));
            } else {
                ui.label(RichText::new("Clic droit sur un bouton : l'automatiser · (A) = dans le clip d'automation affiché").small().color(DIM));
            }
        });
        if let Some(tgt) = automate {
            self.add_auto_lane(ti, tgt);
        }
        if forge {
            let id = self.project.tracks[ti].id;
            self.edit_track_in_forge(id);
        }
    }

    /// Clip d'automation actif pour la piste dans la scène en cours.
    pub fn current_auto_of(&self, ti: usize) -> Option<usize> {
        let scene = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let t = self.project.tracks.get(ti)?;
        self.project.scenes.get(scene).and_then(|s| s.auto_for(t.id)).filter(|&c| c < t.autos.len())
    }

    /// Nouveau clip d'automation (longueur du pattern affiché), actif dans la scène en cours.
    fn new_auto_clip(&mut self, ti: usize) -> Option<usize> {
        let scene = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let bars = self.project.tracks.get(ti)?.patterns.get(self.sel_pattern).map(|p| p.bars).unwrap_or(1);
        let t = self.project.tracks.get_mut(ti)?;
        if t.autos.len() >= MAX_PATTERNS {
            return None;
        }
        t.autos.push(AutoClip { bars, ..AutoClip::default() });
        let (ci, id) = (t.autos.len() - 1, t.id);
        if let Some(s) = self.project.scenes.get_mut(scene) {
            s.set_auto(id, Some(ci));
        }
        self.sel_auto = ci;
        Some(ci)
    }

    /// Crée (si absente) la lane `tgt` dans le clip d'automation de la scène (créé au besoin),
    /// partant de la valeur actuelle, allume l'effet concerné et l'affiche dans l'éditeur.
    pub fn add_auto_lane(&mut self, ti: usize, tgt: AutoTarget) {
        let ci = match self.current_auto_of(ti) {
            Some(c) => c,
            None => match self.new_auto_clip(ti) {
                Some(c) => c,
                None => return,
            },
        };
        self.sel_auto = ci;
        let Some(t) = self.project.tracks.get_mut(ti) else { return };
        let v = match tgt {
            AutoTarget::Volume => crate::seq::engine::db_to_gain(t.vol_db).sqrt() / 1.25,
            AutoTarget::Pan => (t.pan + 1.0) * 0.5,
            AutoTarget::Filter => (t.filter + 1.0) * 0.5,
            AutoTarget::SendA => t.send_a,
            AutoTarget::SendB => t.send_b,
            AutoTarget::Duck => t.sc_amount,
            AutoTarget::Fx(fp) => fp.def().value_to_norm(fp.def().def),
            AutoTarget::Insert(id, pi) => match t.inserts.iter_mut().find(|w| w.0.id == id) {
                Some(w) => {
                    w.0.on = true;
                    match w.0.kind.params().get(pi as usize) {
                        Some(d) => d.value_to_norm(*w.0.p.get(&d.id).unwrap_or(&d.def)),
                        None => 0.5,
                    }
                }
                None => 0.5,
            },
            AutoTarget::Macro(_) => 0.5,
        }
        .clamp(0.0, 1.0);
        let Some(clip) = t.autos.get_mut(ci) else { return };
        if clip.lane(tgt).is_none() {
            clip.lanes.push(AutoLane { target: tgt, values: vec![v; clip.bars as usize * AUTO_STEPS_PER_BAR] });
        }
        self.auto_target = tgt;
        self.auto_draw = true;
        self.toast(format!("Automation A{} : {} · dessine-la sur la grille (✏ actif)", ci + 1, tgt.label_for(&self.project.tracks[ti])));
    }

    /// Bus sélectionné : ce qu'il reçoit (pas de notes à éditer).
    fn bus_panel(&mut self, ui: &mut Ui, ti: usize) {
        let b = &self.project.tracks[ti];
        ui.label(RichText::new(format!("🔀 {} — bus de groupe", b.name)).strong().color(ACCENT));
        ui.label(RichText::new("Un bus ne joue pas de notes : il reçoit les pistes dont la « Sortie » (MIXER) est ce bus, puis passe dans ses effets, son volume et son pan.").color(DIM));
        ui.add_space(6.0);
        let srcs: Vec<(usize, String)> = (0..self.project.tracks.len()).filter(|&i| self.project.parent_of(i) == Some(ti)).map(|i| (i, self.project.tracks[i].name.clone())).collect();
        if srcs.is_empty() {
            ui.label("Aucune piste ne sort encore ici.");
        } else {
            ui.label(format!("Reçoit {} piste(s) :", srcs.len()));
            let mut go = None;
            for (i, n) in &srcs {
                if ui.button(format!("{} {n}", self.project.tracks[*i].icon())).on_hover_text("Sélectionner cette piste").clicked() {
                    go = Some(*i);
                }
            }
            if let Some(i) = go {
                self.select_track(i);
            }
        }
        let out = self.project.parent_of(ti).map(|j| self.project.tracks[j].name.clone()).unwrap_or_else(|| "Master".into());
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Sortie : {out}")).color(DIM));
    }

    pub fn current_pattern_of(&self, ti: usize) -> usize {
        let scene = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let id = self.project.tracks.get(ti).map(|t| t.id).unwrap_or(0);
        self.project.scenes.get(scene).and_then(|s| s.pattern_for(id)).unwrap_or(0)
    }

    fn pattern_editor(&mut self, ui: &mut Ui) {
        let ti = self.sel_track;
        if self.project.tracks[ti].is_bus() {
            self.bus_panel(ui, ti);
            return;
        }
        let scene_now = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let tid = self.project.tracks[ti].id;
        let npat = self.project.tracks[ti].patterns.len();
        if self.sel_pattern >= npat {
            self.sel_pattern = 0;
        }
        let full = ui.available_rect_before_wrap();
        let folded = self.settings.editor_folded;
        let set_w = if folded { 26.0 } else { 196.0 };
        let set_rect = Rect::from_min_size(full.min, vec2(set_w, full.height()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(set_rect), |ui| {
            if folded {
                if ui.add(egui::Button::new("▶").min_size(vec2(22.0, 24.0))).on_hover_text("Déplier les réglages du pattern").clicked() {
                    self.settings.editor_folded = false;
                    self.settings.save();
                }
                return;
            }
            egui::ScrollArea::vertical().id_salt("edset").show(ui, |ui| {
                ui.set_width(set_w - 8.0);
                self.editor_settings(ui, ti, scene_now);
            });
        });
        // sélection : valable pour une piste et un pattern donnés
        let sel_of = (tid, self.sel_pattern);
        if self.sel_of != sel_of {
            self.sel_of = sel_of;
            self.sel_notes.clear();
            self.roll_drag = RollDrag::None;
            self.time_scroll = 0.0;
        }
        let nn = self.project.tracks[ti].patterns[self.sel_pattern].notes.len();
        self.sel_notes.retain(|&i| i < nn);

        let unit = self.grid_unit();
        let is_kit = self.project.tracks[ti].is_kit();
        let plen = self.project.tracks[ti].patterns[self.sel_pattern].len_ticks();
        // tête de lecture : seulement si ce pattern joue dans la scène courante
        let playhead = self.audio.as_ref().and_then(|a| {
            if !a.shared.playing.load(Ordering::Relaxed) {
                return None;
            }
            let in_scene = self.project.scenes.get(scene_now).and_then(|s| s.pattern_for(tid)) == Some(self.sel_pattern);
            let sh = self.project.scenes.get(scene_now).map(|s| s.start_ticks()).unwrap_or(0);
            in_scene.then(|| (a.shared.scene_tick.load(Ordering::Relaxed) + sh).rem_euclid(plen))
        });
        let area = Rect::from_min_max(pos2(set_rect.right() + 8.0, full.top()), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| self.vertical_editor(ui, ti, area, unit, plen, playhead, is_kit));
    }

    /// Colonne de gauche : pattern, longueur, grille, options, pad, automation.
    fn editor_settings(&mut self, ui: &mut Ui, ti: usize, scene_now: usize) {
        let tid = self.project.tracks[ti].id;
        let npat = self.project.tracks[ti].patterns.len();
        let (name, c) = (self.project.tracks[ti].name.clone(), self.project.tracks[ti].color);
        ui.horizontal(|ui| {
            if ui.small_button("◀").on_hover_text("Replier les réglages (plus de place pour l'éditeur)").clicked() {
                self.settings.editor_folded = true;
                self.settings.save();
            }
            ui.label(RichText::new(name).strong().size(15.0).color(col(c)));
        });
        ui.label(RichText::new("Pattern").small().color(DIM));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for i in 0..npat {
                let in_scene = self.project.scenes.get(scene_now).and_then(|s| s.pattern_for(tid)) == Some(i);
                let txt = RichText::new(format!("P{}", i + 1)).color(if in_scene { ACCENT } else { widgets::TEXT });
                let r = ui.selectable_label(self.sel_pattern == i, txt).on_hover_text("Clic : éditer et jouer dans la scène en cours · Clic droit : menu");
                if r.clicked() {
                    self.sel_pattern = i;
                    self.roll_scroll_key = -1;
                    self.focus = Focus::Notes;
                    if let Some(s) = self.project.scenes.get_mut(scene_now) {
                        s.set_pattern(tid, Some(i));
                    }
                }
                r.context_menu(|ui| self.pattern_menu(ui, i));
            }
            if npat < MAX_PATTERNS && ui.small_button("➕").on_hover_text("Nouveau pattern").clicked() {
                let bars = self.project.tracks[ti].patterns[self.sel_pattern].bars;
                self.project.tracks[ti].patterns.push(Pattern { bars, ..Pattern::default() });
                self.sel_pattern = npat;
            }
        });
        let npat = self.project.tracks[ti].patterns.len();
        self.sel_pattern = self.sel_pattern.min(npat - 1);
        ui.horizontal(|ui| {
            if npat < MAX_PATTERNS && ui.small_button("Dupliquer").on_hover_text("Dupliquer le pattern (à la fin)").clicked() {
                let p = self.project.tracks[ti].patterns[self.sel_pattern].clone();
                self.project.tracks[ti].patterns.push(p);
                self.sel_pattern = npat;
            }
            if ui.small_button("Effacer").on_hover_text("Vide le pattern").clicked() {
                self.project.tracks[ti].patterns[self.sel_pattern].notes.clear();
                self.sel_notes.clear();
            }
            if npat > 1 && ui.small_button("🗑").on_hover_text("Supprimer le pattern").clicked() {
                self.project.delete_pattern(ti, self.sel_pattern);
                self.sel_pattern = self.sel_pattern.saturating_sub(1);
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Mesures").small().color(DIM));
        ui.horizontal(|ui| {
            let cur = self.project.tracks[ti].patterns[self.sel_pattern].bars;
            for b in [1u32, 2, 4, 8] {
                if ui.selectable_label(cur == b, b.to_string()).on_hover_text("Longueur du pattern (en allongeant, le contenu est recopié)").clicked() && b != cur {
                    self.project.tracks[ti].patterns[self.sel_pattern].set_bars(b);
                    self.sel_notes.clear();
                }
            }
            let mut n = cur;
            if ui.add(egui::DragValue::new(&mut n).range(1..=8)).on_hover_text("Nombre de mesures au choix, de 1 à 8").changed() && n != cur {
                self.project.tracks[ti].patterns[self.sel_pattern].set_bars(n);
                self.sel_notes.clear();
            }
        });
        ui.label(RichText::new("Grille").small().color(DIM));
        ui.horizontal(|ui| {
            for (d, n) in [(4i64, "1/4"), (8, "1/8"), (16, "1/16"), (32, "1/32")] {
                if ui.selectable_label(self.grid_div == d, n).on_hover_text("Pas de la grille et des déplacements").clicked() {
                    self.grid_div = d;
                }
            }
            ui.checkbox(&mut self.triplet, "T").on_hover_text("Triolets");
        });
        ui.horizontal_wrapped(|ui| {
            if !self.project.tracks[ti].is_kit() {
                ui.checkbox(&mut self.fold, "Gamme").on_hover_text("N'affiche que les notes de la gamme (verrouillage)");
            }
            ui.checkbox(&mut self.quantize, "Quantif.").on_hover_text("Quantifie l'enregistrement live");
            ui.checkbox(&mut self.follow, "Suivre").on_hover_text("L'éditeur suit la tête de lecture");
        });
        if !self.sel_notes.is_empty() {
            ui.label(RichText::new(format!("{} note(s) sélectionnée(s)", self.sel_notes.len())).small().color(ACCENT)).on_hover_text("Échap : désélectionner");
        }
        if !self.project.tracks[ti].is_kit() {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Touches").small().color(DIM));
                let kw = self.key_width();
                if ui.small_button("−").on_hover_text("Touches plus étroites (Alt+molette)").clicked() {
                    self.settings.key_w = (kw - 3.0).max(KEY_W_MIN);
                    self.settings.save();
                }
                if ui.small_button("+").on_hover_text("Touches plus larges (Alt+molette)").clicked() {
                    self.settings.key_w = (kw + 3.0).min(KEY_W_MAX);
                    self.settings.save();
                }
                if ui.small_button("Tout").on_hover_text("Tout le clavier dans la largeur").clicked() {
                    self.settings.key_w = KEY_W_MIN;
                    self.settings.save();
                }
            });
        }
        ui.label(RichText::new("Ctrl+molette : zoom (dézoom = tout voir) · Molette : défiler · Maj+molette : clavier · Alt+molette : largeur des touches").small().color(DIM));
        if self.project.tracks[ti].is_kit() {
            ui.separator();
            self.pad_panel(ui, ti);
        }
        if matches!(self.project.tracks[ti].kind, TrackKind::Sampler(_)) {
            ui.separator();
            self.sampler_panel(ui, ti);
        }
        ui.separator();
        self.auto_settings(ui, ti);
    }

    #[allow(clippy::too_many_arguments)]
    fn vertical_editor(&mut self, ui: &mut Ui, ti: usize, area: Rect, unit: i64, plen: i64, playhead: Option<i64>, is_kit: bool) {
        let head_h = 22.0;
        let gut = 30.0;
        let vel_w = 40.0;
        let auto_w = 46.0;
        let beat_w = 16.0;
        // piano roll : barre de défilement du clavier sous la grille
        let bar_h = if is_kit { 0.0 } else { 10.0 };
        let body = Rect::from_min_max(pos2(area.left() + gut, area.top() + head_h), pos2(area.right() - vel_w - auto_w - 8.0 - beat_w, area.bottom() - bar_h));
        if body.width() < 60.0 || body.height() < 60.0 {
            return;
        }
        // échelle du temps : zoom 1 = tout le pattern visible (pas de défilement) ;
        // au maximum, une triple-croche fait 18 px
        let fit = body.height() / plen as f32;
        let zmax = (18.0 / (PPQ / 8) as f32 / fit).max(1.0);
        self.zoom = self.zoom.clamp(1.0, zmax);
        let mut ppt = fit * self.zoom;
        let hover = ui.rect_contains_pointer(area);
        if hover {
            // Ctrl+molette arrive en geste de zoom, Maj+molette en défilement horizontal
            let (d, z, shift, alt, pos) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.modifiers.shift, i.modifiers.alt, i.pointer.hover_pos()));
            if alt && !is_kit && (d.x + d.y).abs() > 0.1 {
                self.settings.key_w = (self.key_width() + (d.x + d.y) / 20.0).clamp(KEY_W_MIN, KEY_W_MAX);
            } else if (z - 1.0).abs() > 1e-4 {
                // le temps sous la souris reste en place
                let my = pos.map(|p| p.y.clamp(body.top(), body.bottom())).unwrap_or(body.top());
                let t_m = self.time_scroll + (my - body.top()) / ppt;
                self.zoom = (self.zoom * z).clamp(1.0, zmax);
                ppt = fit * self.zoom;
                self.time_scroll = t_m - (my - body.top()) / ppt;
            } else if shift && !is_kit && (d.x + d.y).abs() > 0.1 {
                self.roll_scroll_key -= ((d.x + d.y) / 18.0).round() as i32;
            } else if d.y.abs() > 0.1 {
                self.time_scroll -= d.y / ppt;
            }
        }
        let vis = body.height() / ppt;
        let max_t0 = (plen as f32 - vis).max(0.0);
        if let (Some(ph), true) = (playhead, self.follow) {
            let ph = ph as f32;
            if ph < self.time_scroll || ph > self.time_scroll + vis * 0.9 {
                self.time_scroll = ph - vis * 0.05;
            }
        }
        self.time_scroll = self.time_scroll.clamp(0.0, max_t0);
        let mut g = VGeo { body, t0: self.time_scroll, ppt, cw: body.width() / PADS as f32, c0: 0 };
        let head = Rect::from_min_max(pos2(body.left(), area.top()), pos2(body.right(), body.top() - 2.0));
        // gouttières : numéros de mesure à gauche, temps (1 2 3 4) à droite
        let gp = ui.painter_at(Rect::from_min_max(pos2(area.left(), body.top()), pos2(body.left(), body.bottom())));
        let bp = ui.painter_at(Rect::from_min_max(pos2(body.right(), body.top()), pos2(body.right() + beat_w + 2.0, body.bottom())));
        let mut t = 0;
        while t < plen {
            let y = g.y(t);
            if y > body.top() - 1.0 && y < body.bottom() {
                if t % BAR == 0 {
                    gp.text(pos2(body.left() - 4.0, y + 1.0), egui::Align2::RIGHT_TOP, (t / BAR + 1).to_string(), egui::FontId::proportional(12.0), widgets::TEXT);
                }
                let beat = (t % BAR) / PPQ + 1;
                bp.text(pos2(body.right() + beat_w / 2.0 + 1.0, y + 1.0), egui::Align2::CENTER_TOP, beat.to_string(), egui::FontId::proportional(if beat == 1 { 11.0 } else { 9.5 }), if beat == 1 { widgets::TEXT } else { DIM });
            }
            t += PPQ;
        }
        self.time_gutter(ui, g, Rect::from_min_max(pos2(area.left(), body.top()), pos2(body.left() - 1.0, body.bottom())), unit, plen);
        if is_kit {
            self.kit_grid(ui, ti, head, g, unit, plen, playhead);
        } else {
            let keys: Vec<i32> = self.roll_keys().into_iter().rev().collect();
            g.cw = self.key_width().max(body.width() / keys.len() as f32);
            let vis_c = (body.width() / g.cw).floor() as i32;
            let max_c0 = (keys.len() as i32 - vis_c).max(0);
            // barre de défilement du clavier : clic ou glisser pour s'y déplacer
            let sb = Rect::from_min_max(pos2(body.left(), body.bottom() + 2.0), pos2(body.right(), area.bottom()));
            let sresp = ui.interact(sb, Id::new("roll_hbar"), Sense::click_and_drag());
            let n = keys.len().max(1) as f32;
            if max_c0 > 0 {
                if let Some(p) = sresp.interact_pointer_pos().filter(|_| sresp.dragged() || sresp.clicked()) {
                    let c = ((p.x - sb.left()) / sb.width() * n - vis_c as f32 / 2.0).round() as i32;
                    self.roll_scroll_key = c.clamp(0, max_c0);
                }
            }
            if self.roll_scroll_key < 0 {
                let notes = &self.project.tracks[ti].patterns[self.sel_pattern].notes;
                let center = if notes.is_empty() { 60 } else { notes.iter().map(|n| n.key as i32).sum::<i32>() / notes.len() as i32 };
                let c = keys.iter().position(|k| *k >= center).unwrap_or(0) as i32;
                self.roll_scroll_key = c - vis_c / 2;
            }
            self.roll_scroll_key = self.roll_scroll_key.clamp(0, max_c0);
            g.c0 = self.roll_scroll_key;
            if max_c0 > 0 {
                let sp = ui.painter_at(sb);
                sp.rect_filled(sb, CornerRadius::same(3), Color32::from_rgb(18, 20, 25));
                let x0 = sb.left() + g.c0 as f32 / n * sb.width();
                let x1 = sb.left() + (g.c0 + vis_c).min(keys.len() as i32) as f32 / n * sb.width();
                let hot = sresp.hovered() || sresp.dragged();
                sp.rect_filled(Rect::from_min_max(pos2(x0, sb.top()), pos2(x1, sb.bottom())), CornerRadius::same(3), if hot { ACCENT } else { DIM });
                // repères des notes du pattern
                let notes = &self.project.tracks[ti].patterns[self.sel_pattern].notes;
                for nt in notes {
                    if let Some(c) = keys.iter().position(|k| *k == nt.key as i32) {
                        let x = sb.left() + (c as f32 + 0.5) / n * sb.width();
                        sp.line_segment([pos2(x, sb.top() + 2.0), pos2(x, sb.bottom() - 2.0)], Stroke::new(1.0_f32, col(self.project.tracks[ti].color)));
                    }
                }
                if sresp.hovered() {
                    self.set_hint("Barre du clavier : clic ou glisser pour se déplacer · Maj+molette : défiler · Alt+molette : largeur des touches");
                }
            }
            self.piano_roll(ui, ti, head, g, &keys, unit, plen, playhead);
        }
        self.auto_overlay(ui, ti, g, plen);
        let vel = Rect::from_min_max(pos2(body.right() + beat_w + 4.0, body.top()), pos2(body.right() + beat_w + 4.0 + vel_w, body.bottom()));
        self.velocity_lane(ui, ti, vel, g, unit, is_kit);
        let au = Rect::from_min_max(pos2(vel.right() + 4.0, body.top()), pos2(vel.right() + 4.0 + auto_w, body.bottom()));
        self.auto_lane(ui, ti, au, g);
        let hp = ui.painter();
        hp.text(pos2(vel.center().x, head.center().y), egui::Align2::CENTER_CENTER, "Vél.", egui::FontId::proportional(10.5), DIM);
        let short = self.auto_target.short_for(&self.project.tracks[ti]);
        hp.text(pos2(au.center().x, head.center().y), egui::Align2::CENTER_CENTER, short, egui::FontId::proportional(10.5), MODC);
    }

    /// Fin d'un geste dans l'éditeur : coupe les notes jouées, retrie en gardant la sélection.
    fn end_gesture(&mut self, ti: usize) {
        let id = self.project.tracks[ti].id;
        if let Some(k) = self.drag_key.take() {
            self.send(Cmd::TrackNote { id, key: k, vel: 0.0, on: false });
        }
        if let RollDrag::Move { .. } | RollDrag::Resize { .. } = self.roll_drag {
            let mut sel = std::mem::take(&mut self.sel_notes);
            if let Some(p) = self.project.tracks[ti].patterns.get_mut(self.sel_pattern) {
                p.sort_keep(&mut sel);
            }
            self.sel_notes = sel;
        }
        self.roll_drag = RollDrag::None;
        self.drag_orig.clear();
    }
    /// Joue la note sous la souris pendant un geste (une seule à la fois).
    fn audition(&mut self, ti: usize, key: u8, vel: f32) {
        if self.drag_key == Some(key) {
            return;
        }
        let id = self.project.tracks[ti].id;
        if let Some(k) = self.drag_key.take() {
            self.send(Cmd::TrackNote { id, key: k, vel: 0.0, on: false });
        }
        self.send(Cmd::TrackNote { id, key, vel, on: true });
        self.drag_key = Some(key);
    }
    fn snapshot_sel(&mut self, ti: usize, first: Option<usize>) {
        let pat = &self.project.tracks[ti].patterns[self.sel_pattern];
        let mut v: Vec<(usize, Note)> = self.sel_notes.iter().filter_map(|&i| pat.notes.get(i).cloned().map(|n| (i, n))).collect();
        // la note saisie en premier : c'est elle qu'on entend pendant le déplacement
        if let Some(f) = first {
            if let Some(k) = v.iter().position(|(i, _)| *i == f) {
                v.swap(0, k);
            }
        }
        self.drag_orig = v;
    }

    /// Lignes horizontales de la grille (pas, temps, mesures) et tête de lecture.
    /// Gouttière des mesures : choisir une zone de temps, la boucler ; dessine zone et boucle.
    fn time_gutter(&mut self, ui: &mut Ui, g: VGeo, gut: Rect, unit: i64, plen: i64) {
        let resp = ui.interact(gut, Id::new("time_gut"), Sense::click_and_drag());
        if resp.hovered() {
            self.set_hint(HINT_GUT);
        }
        let tick_at = |y: f32| (g.tick(y) as i64).clamp(0, plen);
        if resp.clicked() || resp.secondary_clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = tick_at(p.y);
                // clic droit dans une zone existante : on la garde
                if !(resp.secondary_clicked() && self.time_sel.is_some_and(|(a, b)| t >= a && t < b)) {
                    let a = t / BAR * BAR;
                    self.time_sel = Some((a, (a + BAR).min(plen)));
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let (Some(o), Some(p)) = (ui.input(|i| i.pointer.press_origin()), resp.interact_pointer_pos()) {
                let (t0, t1) = (tick_at(o.y), tick_at(p.y));
                let a = t0.min(t1) / unit * unit;
                let b = ((t0.max(t1) + unit - 1) / unit * unit).max(a + unit).min(plen);
                self.time_sel = Some((a, b));
            }
        }
        resp.context_menu(|ui| {
            if let Some((a, b)) = self.time_sel {
                ui.label(RichText::new(format!("{} → {}", util::tick_label(a), util::tick_label(b))).small().color(DIM));
                if ui.button("🔁 Boucler cette zone").clicked() {
                    self.loop_here(a, b);
                    ui.close_menu();
                }
                if ui.button("Sélectionner les notes de la zone").clicked() {
                    self.select_notes_in(a, b);
                    ui.close_menu();
                }
            }
            if self.loop_region.is_some() && ui.add(egui::Button::new("Arrêter la boucle").shortcut_text("Échap")).clicked() {
                self.set_loop(None);
                ui.close_menu();
            }
        });
        let scene_now = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let band = |a: i64, b: i64| Rect::from_min_max(pos2(gut.left(), g.y(a).max(g.body.top())), pos2(g.body.right(), g.y(b).min(g.body.bottom())));
        let p = ui.painter_at(Rect::from_min_max(gut.min, g.body.max));
        if let Some((a, b)) = self.time_sel {
            let r = band(a, b);
            p.rect_filled(r, CornerRadius::ZERO, Color32::from_white_alpha(14));
            p.rect_filled(Rect::from_min_max(r.min, pos2(gut.right(), r.bottom())), CornerRadius::ZERO, Color32::from_white_alpha(40));
        }
        if let Some((_, a, b)) = self.loop_region.filter(|l| l.0 == scene_now) {
            let r = band(a, b);
            p.rect_filled(Rect::from_min_max(r.min, pos2(gut.left() + 4.0, r.bottom())), CornerRadius::same(2), MODC);
            for y in [g.y(a), g.y(b)] {
                if y >= g.body.top() && y <= g.body.bottom() {
                    p.line_segment([pos2(gut.left(), y), pos2(g.body.right(), y)], Stroke::new(1.5_f32, MODC));
                }
            }
        }
    }

    fn time_lines(p: &egui::Painter, g: VGeo, unit: i64, plen: i64) {
        let mut t = 0;
        while t <= plen {
            let y = g.y(t);
            if y >= g.body.top() - 1.0 && y <= g.body.bottom() + 1.0 {
                let c = if t % BAR == 0 { Color32::from_gray(120) } else if t % PPQ == 0 { Color32::from_gray(66) } else { Color32::from_gray(42) };
                let w: f32 = if t % BAR == 0 { 2.0 } else { 1.0 };
                p.line_segment([pos2(g.body.left(), y), pos2(g.body.right(), y)], Stroke::new(w, c));
            }
            t += unit;
        }
    }
    fn playhead_line(p: &egui::Painter, g: VGeo, playhead: Option<i64>) {
        if let Some(ph) = playhead {
            let y = g.y(ph);
            p.line_segment([pos2(g.body.left(), y), pos2(g.body.right(), y)], Stroke::new(2.0_f32, Color32::WHITE));
        }
    }
    fn marquee(&self, p: &egui::Painter, ui: &Ui) {
        if let (RollDrag::Marquee { from, .. }, Some(pos)) = (self.roll_drag, ui.ctx().pointer_latest_pos()) {
            let r = Rect::from_two_pos(from, pos);
            p.rect_filled(r, CornerRadius::ZERO, ACCENT.gamma_multiply(0.12));
            p.rect_stroke(r, CornerRadius::ZERO, Stroke::new(1.0_f32, ACCENT), egui::StrokeKind::Inside);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn kit_grid(&mut self, ui: &mut Ui, ti: usize, head: Rect, g: VGeo, unit: i64, plen: i64, playhead: Option<i64>) {
        let cols = PADS;
        let body = g.body;
        let resp = ui.interact(body, Id::new("kit_body"), Sense::click_and_drag());
        let hresp = ui.interact(head, Id::new("kit_head"), Sense::click());
        let steps = (plen / unit).max(1);
        let tcol = col(self.project.tracks[ti].color);
        let pads: Vec<String> = match &self.project.tracks[ti].kind {
            TrackKind::Kit { pads } => pads.iter().enumerate().map(|(i, pd)| if pd.name.is_empty() { format!("Pad {}", i + 1) } else { pd.name.clone() }).collect(),
            _ => vec![],
        };
        let col_at = |pos: Pos2| g.col(pos.x) as i64;
        // son glissé au-dessus d'une colonne (corps ou en-tête)
        let dnd_hover = resp.dnd_hover_payload::<DragItem>().or_else(|| hresp.dnd_hover_payload::<DragItem>());
        let drop_col = dnd_hover.filter(|d| matches!(**d, DragItem::Lib(_))).and_then(|_| ui.ctx().pointer_latest_pos()).map(col_at).filter(|c| (0..cols as i64).contains(c));
        let hp = ui.painter_at(head);
        let p = ui.painter_at(body);
        for c in 0..cols {
            let x = g.x(c as i32);
            let hr = Rect::from_min_size(pos2(x + 1.0, head.top()), vec2(g.cw - 2.0, head.height()));
            hp.rect_filled(hr, CornerRadius::same(3), if c == self.sel_pad { PANEL2 } else { PANEL });
            let name: String = pads.get(c).cloned().unwrap_or_default().chars().take(((g.cw - 6.0) / 6.0).max(2.0) as usize).collect();
            hp.text(hr.center(), egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(10.5), if c == self.sel_pad { ACCENT } else { widgets::TEXT });
            let s0 = ((g.t0 / unit as f32) as i64).max(0);
            for s in s0..steps {
                let y = g.y(s * unit);
                if y > body.bottom() {
                    break;
                }
                let cr = Rect::from_min_size(pos2(x + 1.0, y + 1.0), vec2(g.cw - 2.0, unit as f32 * g.ppt - 2.0));
                let beat = (s * unit) % PPQ == 0;
                let bar = (s * unit) % BAR == 0;
                p.rect_filled(cr, CornerRadius::same(2), if bar { Color32::from_rgb(44, 48, 60) } else if beat { Color32::from_rgb(38, 42, 52) } else { Color32::from_rgb(30, 33, 41) });
            }
            if drop_col == Some(c as i64) {
                p.rect_stroke(Rect::from_min_max(pos2(x, body.top()), pos2(x + g.cw, body.bottom())), CornerRadius::same(3), Stroke::new(2.0_f32, ACCENT), egui::StrokeKind::Inside);
            }
        }
        let mut t = 0;
        while t <= plen {
            let y = g.y(t);
            if y >= body.top() && y <= body.bottom() {
                p.line_segment([pos2(body.left(), y), pos2(body.right(), y)], Stroke::new(2.0_f32, Color32::from_gray(110)));
            }
            t += BAR;
        }
        let cell = |n: &Note| -> Rect { Rect::from_min_size(pos2(g.x(n.key as i32) + 1.0, g.y(n.start) + 1.0), vec2(g.cw - 2.0, (unit as f32 * g.ppt - 2.0).max(3.0))) };
        let pat = &self.project.tracks[ti].patterns[self.sel_pattern];
        for (i, n) in pat.notes.iter().enumerate() {
            if n.key as usize >= cols {
                continue;
            }
            let cr = cell(n);
            if cr.bottom() < body.top() || cr.top() > body.bottom() {
                continue;
            }
            p.rect_filled(cr, CornerRadius::same(2), tcol.gamma_multiply(0.35 + 0.65 * n.vel));
            if self.sel_notes.contains(&i) {
                p.rect_stroke(cr, CornerRadius::same(2), Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Inside);
            }
        }
        Self::playhead_line(&p, g, playhead);
        self.marquee(&p, ui);
        if resp.hovered() || hresp.hovered() {
            self.set_hint(HINT_KIT);
        }
        // ----- dépôt d'un son sur un pad -----
        for r in [&resp, &hresp] {
            if let Some(d) = r.dnd_release_payload::<DragItem>() {
                if let (DragItem::Lib(i), Some(c)) = (*d, ui.ctx().pointer_latest_pos().map(col_at)) {
                    if (0..cols as i64).contains(&c) {
                        self.sel_pad = c as usize;
                        self.lib_to_pad(i, ti, c as usize);
                    }
                }
            }
        }
        // en-tête : choisir et écouter le pad
        if hresp.clicked() {
            if let Some(c) = hresp.interact_pointer_pos().map(col_at).filter(|c| (0..cols as i64).contains(c)) {
                self.sel_pad = c as usize;
                self.focus = Focus::Notes;
                let id = self.project.tracks[ti].id;
                self.send(Cmd::TrackNote { id, key: c as u8, vel: 0.9, on: true });
            }
        }
        // ----- interactions -----
        let mods = ui.input(|i| i.modifiers);
        let multi = mods.command || mods.shift;
        let step_at = |pos: Pos2| -> i64 { ((g.tick(pos.y) as i64) / unit).clamp(0, steps - 1) * unit };
        let note_at = |pat: &Pattern, c: i64, start: i64| pat.notes.iter().position(|n| n.key as i64 == c && n.start >= start && n.start < start + unit);
        let paint_id = Id::new("kit_paint");
        if resp.secondary_clicked() {
            self.focus = Focus::Notes;
            if let Some(pos) = resp.interact_pointer_pos() {
                let c = col_at(pos);
                if (0..cols as i64).contains(&c) {
                    let start = step_at(pos);
                    self.ctx_tick = start;
                    if let Some(i) = note_at(&self.project.tracks[ti].patterns[self.sel_pattern], c, start) {
                        if !self.sel_notes.contains(&i) {
                            self.sel_notes = vec![i];
                        }
                    }
                }
            }
        }
        resp.context_menu(|ui| self.notes_menu(ui));
        let started = resp.drag_started_by(egui::PointerButton::Primary);
        if (started || resp.clicked()) && self.roll_drag == RollDrag::None {
            let pos = if started { ui.input(|i| i.pointer.press_origin()) } else { resp.interact_pointer_pos() };
            self.focus = Focus::Notes;
            ui.data_mut(|d| d.remove::<bool>(paint_id));
            if let Some(pos) = pos {
                let c = col_at(pos);
                if (0..cols as i64).contains(&c) {
                    let start = step_at(pos);
                    let hit = note_at(&self.project.tracks[ti].patterns[self.sel_pattern], c, start);
                    match (multi, hit, started) {
                        (true, Some(i), false) => {
                            if let Some(k) = self.sel_notes.iter().position(|&x| x == i) {
                                self.sel_notes.remove(k);
                            } else {
                                self.sel_notes.push(i);
                            }
                        }
                        (false, Some(i), true) if self.sel_notes.contains(&i) => {
                            self.snapshot_sel(ti, Some(i));
                            self.roll_drag = RollDrag::Move { tick: start, row: c as i32 };
                        }
                        // glisser dans le vide : rectangle de sélection (Maj : ajoute) ; Ctrl+glisser : peindre
                        (_, None, true) if !mods.command => {
                            if !mods.shift {
                                self.sel_notes.clear();
                            }
                            self.snapshot_sel(ti, None);
                            self.roll_drag = RollDrag::Marquee { from: pos, add: mods.shift };
                        }
                        (true, None, false) => {}
                        _ => {
                            // peinture : ajoute si la case est vide, efface sinon (tout le geste fait pareil)
                            self.sel_notes.clear();
                            ui.data_mut(|d| d.insert_temp(paint_id, hit.is_none()));
                        }
                    }
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let c = col_at(pos);
                match self.roll_drag {
                    RollDrag::Move { tick, row: c0 } => {
                        let cols_v: Vec<i32> = (0..cols as i32).collect();
                        let dt = step_at(pos) - tick;
                        let orig = self.drag_orig.clone();
                        self.project.tracks[ti].patterns[self.sel_pattern].move_notes(&orig, dt, c as i32 - c0, &cols_v);
                        if let Some((i, _)) = orig.first() {
                            if let Some(n) = self.project.tracks[ti].patterns[self.sel_pattern].notes.get(*i).cloned() {
                                self.audition(ti, n.key, n.vel);
                            }
                        }
                    }
                    RollDrag::Marquee { from, add } => {
                        let r = Rect::from_two_pos(from, pos);
                        let base: Vec<usize> = if add { self.drag_orig.iter().map(|(i, _)| *i).collect() } else { Vec::new() };
                        let pat = &self.project.tracks[ti].patterns[self.sel_pattern];
                        let mut sel = base;
                        for (i, n) in pat.notes.iter().enumerate() {
                            if (n.key as usize) < cols && cell(n).intersects(r) && !sel.contains(&i) {
                                sel.push(i);
                            }
                        }
                        self.sel_notes = sel;
                    }
                    _ => {
                        let paint: Option<bool> = ui.data(|d| d.get_temp(paint_id));
                        if let Some(add) = paint {
                            if (0..cols as i64).contains(&c) && body.contains(pos) {
                                let start = step_at(pos);
                                let key = c as u8;
                                let pat = &mut self.project.tracks[ti].patterns[self.sel_pattern];
                                let exists = pat.notes.iter().any(|n| n.key == key && n.start >= start && n.start < start + unit);
                                if add && !exists {
                                    pat.notes.push(Note { start, len: unit, key, vel: self.new_vel });
                                    pat.sort();
                                    self.sel_pad = c as usize;
                                } else if !add && exists {
                                    pat.notes.retain(|n| !(n.key == key && n.start >= start && n.start < start + unit));
                                }
                            }
                        }
                    }
                }
            }
        }
        if resp.drag_stopped() || resp.clicked() || (!resp.is_pointer_button_down_on() && (self.roll_drag != RollDrag::None || self.drag_key.is_some())) {
            ui.data_mut(|d| d.remove::<bool>(paint_id));
            self.end_gesture(ti);
        }
    }

    fn pad_panel(&mut self, ui: &mut Ui, ti: usize) {
        let one_shots: Vec<_> = self.lib.iter().filter(|i| i.kind == LibKind::OneShot).cloned().collect();
        let all: Vec<_> = self.lib.clone();
        let sp = self.sel_pad;
        let mut preview = false;
        let mut to_sampler = false;
        if let TrackKind::Kit { pads } = &mut self.project.tracks[ti].kind {
            let Some(pad) = pads.get_mut(sp) else { return };
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Pad {}", sp + 1)).strong().color(ACCENT));
                ui.add(egui::TextEdit::singleline(&mut pad.name).desired_width(120.0));
            });
            // son de la bibliothèque : nom du dossier ; fichier rapatrié dans le projet (files\) ou externe : nom du fichier
            let cur = pad
                .sample
                .as_ref()
                .map(|s| {
                    let p = std::path::Path::new(s);
                    let dir = p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                    if s.starts_with(&*util::library_dir().to_string_lossy()) && !dir.is_empty() {
                        dir
                    } else {
                        p.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
                    }
                })
                .unwrap_or_else(|| "— vide —".into());
            egui::ComboBox::from_id_salt("padsmp")
                .width(180.0)
                .selected_text(cur)
                .show_ui(ui, |ui| {
                    ui.label(RichText::new("One-shots").small().color(DIM));
                    for it in one_shots.iter().chain(all.iter().filter(|i| i.kind == LibKind::Instrument)) {
                        if ui.selectable_label(false, format!("{} ({})", it.name, it.category)).clicked() {
                            pad.sample = Some(it.wav().to_string_lossy().to_string());
                            pad.name = it.name.clone();
                            preview = true;
                        }
                    }
                    ui.separator();
                    if ui.button("📁 Fichier WAV…").clicked() {
                        if let Some(f) = rfd::FileDialog::new().add_filter("WAV", &["wav"]).pick_file() {
                            pad.name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                            pad.sample = Some(f.to_string_lossy().to_string());
                            preview = true;
                        }
                    }
                    if ui.button("Vider").clicked() {
                        pad.sample = None;
                    }
                })
                .response
                .on_hover_text("Son du pad (ou glisse un son depuis 📚 SONS, ou un WAV depuis l'Explorateur)");
            ui.horizontal_wrapped(|ui| {
                let mut v = pad.level;
                if widgets::knob(ui, &pdef("Niveau", 0.0, 1.5, 0.8, Curve::Lin, ""), &mut v, 0.0, None).changed() {
                    pad.level = v;
                }
                let mut v = pad.pan;
                if widgets::knob(ui, &pdef("Pan", -1.0, 1.0, 0.0, Curve::Lin, ""), &mut v, 0.0, None).changed() {
                    pad.pan = v;
                }
                let mut v = pad.tune;
                if widgets::knob(ui, &pdef("Accord", -24.0, 24.0, 0.0, Curve::Lin, "st"), &mut v, 0.0, None).changed() {
                    pad.tune = v;
                }
                let mut v = pad.decay;
                if widgets::knob(ui, &pdef("Decay", 0.0, 4.0, 0.0, Curve::Pow3, "s"), &mut v, 0.0, None).on_hover_text("0 = lecture complète").changed() {
                    pad.decay = v;
                }
            });
            if pad.sample.is_some() && ui.small_button("🎵 En piste sample mélodique").on_hover_text("Ce son sur sa propre piste, joué sur tout le clavier").clicked() {
                to_sampler = true;
            }
            ui.horizontal(|ui| {
                ui.checkbox(&mut pad.reverse, "Reverse");
                ui.label(RichText::new("Choke").small().color(DIM));
                let mut c = pad.choke as i32;
                if ui.add(egui::DragValue::new(&mut c).range(0..=8)).on_hover_text("Les pads d'un même groupe se coupent (ex. hi-hat ouvert/fermé)").changed() {
                    pad.choke = c as u8;
                }
            });
        }
        if to_sampler {
            self.pad_to_sampler(ti, sp);
            return;
        }
        if preview {
            // l'instantané est envoyé avant la note par sync() à l'image suivante : on prévisualise via l'aperçu
            if let TrackKind::Kit { pads } = &self.project.tracks[ti].kind {
                if let Some(s) = pads[sp].sample.clone() {
                    let smp = App::load_sample_cached(&mut self.samples, &s);
                    self.send(Cmd::PreviewSample(smp));
                }
            }
        }
    }

    /// Réglages d'une piste « sample mélodique » : son, forme d'onde (début/fin/boucle), hauteur, enveloppe.
    fn sampler_panel(&mut self, ui: &mut Ui, ti: usize) {
        let lib: Vec<_> = self.lib.clone();
        let path = match &self.project.tracks[ti].kind {
            TrackKind::Sampler(s) => s.sample.clone(),
            _ => return,
        };
        let smp = path.as_deref().and_then(|p| App::load_sample_cached(&mut self.samples, p));
        let TrackKind::Sampler(s) = &mut self.project.tracks[ti].kind else { return };
        ui.label(RichText::new("🎵 SAMPLE MÉLODIQUE").small().strong().color(ACCENT));
        let cur = if s.sample.is_none() { "— vide —".to_string() } else { s.source.clone() };
        egui::ComboBox::from_id_salt("smpsrc").width(180.0).selected_text(cur).show_ui(ui, |ui| {
            for it in &lib {
                if ui.selectable_label(s.lib_id.as_deref() == Some(it.id.as_str()), format!("{} ({})", it.name, it.category)).clicked() {
                    s.sample = Some(it.wav().to_string_lossy().to_string());
                    s.source = it.name.clone();
                    s.lib_id = Some(it.id.clone());
                    s.root = it.note;
                }
            }
            ui.separator();
            if ui.button("📁 Fichier WAV…").clicked() {
                if let Some(f) = rfd::FileDialog::new().add_filter("WAV", &["wav"]).pick_file() {
                    s.source = f.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
                    s.sample = Some(f.to_string_lossy().to_string());
                    s.lib_id = None;
                }
            }
        });
        // forme d'onde : début (vert), fin (rouge), début de boucle (violet) ; glisser un repère
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width().min(184.0), 64.0), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(18, 20, 25));
        if let Some(smp) = &smp {
            let n = smp.l.len().max(1);
            let w = rect.width() as usize;
            for x in 0..w {
                let a = x * n / w;
                let b = ((x + 1) * n / w).max(a + 1).min(n);
                let (mut lo, mut hi) = (0.0f32, 0.0f32);
                for i in (a..b).step_by(((b - a) / 64).max(1)) {
                    lo = lo.min(smp.l[i]);
                    hi = hi.max(smp.l[i]);
                }
                let xx = rect.left() + x as f32 + 0.5;
                let inside = (x as f32 / w as f32) >= s.start && (x as f32 / w as f32) <= s.end;
                p.line_segment([pos2(xx, rect.center().y - hi.min(1.0) * 30.0), pos2(xx, rect.center().y - lo.max(-1.0) * 30.0)], Stroke::new(1.0_f32, if inside { Color32::from_gray(170) } else { Color32::from_gray(70) }));
            }
        }
        let fx = |f: f32| rect.left() + f.clamp(0.0, 1.0) * rect.width();
        p.line_segment([pos2(fx(s.start), rect.top()), pos2(fx(s.start), rect.bottom())], Stroke::new(2.0_f32, Color32::from_rgb(90, 220, 120)));
        p.line_segment([pos2(fx(s.end), rect.top()), pos2(fx(s.end), rect.bottom())], Stroke::new(2.0_f32, Color32::from_rgb(255, 90, 90)));
        if s.looped {
            p.line_segment([pos2(fx(s.loop_start), rect.top()), pos2(fx(s.loop_start), rect.bottom())], Stroke::new(2.0_f32, MODC));
        }
        let drag_id = Id::new("smp_marker");
        if resp.drag_started() || resp.clicked() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let mut cands = vec![(0u8, s.start), (1u8, s.end)];
                if s.looped {
                    cands.push((2u8, s.loop_start));
                }
                let m = cands.iter().min_by(|a, b| (fx(a.1) - pos.x).abs().partial_cmp(&(fx(b.1) - pos.x).abs()).unwrap_or(std::cmp::Ordering::Equal)).map(|c| c.0).unwrap_or(0);
                ui.data_mut(|d| d.insert_temp(drag_id, m));
            }
        }
        if let (Some(pos), true) = (resp.interact_pointer_pos(), resp.dragged() || resp.clicked()) {
            let f = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
            match ui.data(|d| d.get_temp::<u8>(drag_id)).unwrap_or(0) {
                0 => s.start = f.min(s.end - 0.001),
                1 => s.end = f.max(s.start + 0.001),
                _ => s.loop_start = f.clamp(s.start, s.end - 0.001),
            }
        }
        resp.on_hover_text("Glisser les repères : début (vert), fin (rouge), début de boucle (violet)");
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.looped, "Boucle").on_hover_text("Le son tourne entre le repère violet et la fin tant que la note est tenue");
            ui.checkbox(&mut s.mono, "Mono").on_hover_text("Une note à la fois, legato (avec le glide : glissé façon 303)");
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Note d'origine").small().color(DIM));
            let mut r = s.root as i32;
            if ui.add(egui::DragValue::new(&mut r).range(0..=127).custom_formatter(|v, _| util::note_name(v as i32))).on_hover_text("La note qui joue le son à sa hauteur d'origine").changed() {
                s.root = r as u8;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut v = s.level;
            if widgets::knob(ui, &pdef("Niveau", 0.0, 1.5, 1.0, Curve::Lin, ""), &mut v, 0.0, None).changed() {
                s.level = v;
            }
            let mut v = s.tune;
            if widgets::knob(ui, &pdef("Accord", -24.0, 24.0, 0.0, Curve::Lin, "st"), &mut v, 0.0, None).changed() {
                s.tune = v;
            }
            let mut v = s.glide;
            if widgets::knob(ui, &pdef("Glide", 0.0, 1.0, 0.0, Curve::Pow3, "s"), &mut v, 0.0, None).changed() {
                s.glide = v;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let mut v = s.attack;
            if widgets::knob(ui, &pdef("Attaque", 0.001, 2.0, 0.002, Curve::Pow3, "s"), &mut v, 0.0, None).changed() {
                s.attack = v;
            }
            let mut v = s.decay;
            if widgets::knob(ui, &pdef("Déclin", 0.001, 4.0, 0.3, Curve::Pow3, "s"), &mut v, 0.0, None).changed() {
                s.decay = v;
            }
            let mut v = s.sustain;
            if widgets::knob(ui, &pdef("Maintien", 0.0, 1.0, 1.0, Curve::Lin, ""), &mut v, 0.0, None).changed() {
                s.sustain = v;
            }
            let mut v = s.release;
            if widgets::knob(ui, &pdef("Relâche", 0.002, 4.0, 0.08, Curve::Pow3, "s"), &mut v, 0.0, None).changed() {
                s.release = v;
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn piano_roll(&mut self, ui: &mut Ui, ti: usize, head: Rect, g: VGeo, keys: &[i32], unit: i64, plen: i64, playhead: Option<i64>) {
        let body = g.body;
        let resp = ui.interact(body, Id::new("roll_body"), Sense::click_and_drag());
        let hresp = ui.interact(head, Id::new("roll_head"), Sense::click_and_drag());
        if resp.hovered() || hresp.hovered() {
            self.set_hint(HINT_ROLL);
        }
        let hp = ui.painter_at(head);
        let p = ui.painter_at(body);
        let tcol = col(self.project.tracks[ti].color);
        let col_of = |key: i32| keys.iter().position(|k| *k == key).map(|i| i as i32);
        let vis_c = (body.width() / g.cw).ceil() as i32;
        // clavier horizontal en haut, colonnes de notes en dessous
        for c in g.c0..(g.c0 + vis_c).min(keys.len() as i32) {
            let key = keys[c as usize];
            let x = g.x(c);
            let black = [1, 3, 6, 8, 10].contains(&(key.rem_euclid(12)));
            let ins = in_scale(self.project.key, self.project.scale, key);
            let kr = Rect::from_min_size(pos2(x, head.top()), vec2(g.cw - 1.0, head.height()));
            hp.rect_filled(kr, CornerRadius::ZERO, if black { Color32::from_rgb(25, 27, 32) } else { Color32::from_rgb(200, 204, 212) });
            // nom de chaque touche ; si la touche est étroite, l'octave passe au-dessus de la lettre
            let tc = if black { Color32::from_gray(170) } else { Color32::from_gray(50) };
            let name = util::note_name(key);
            if g.cw >= 22.0 {
                hp.text(pos2(kr.center().x, kr.bottom() - 2.0), egui::Align2::CENTER_BOTTOM, name, egui::FontId::proportional(9.0), tc);
            } else {
                let (letter, oct) = name.split_at(if name.as_bytes().get(1) == Some(&b'#') { 2 } else { 1 });
                let fs = (g.cw * 0.62).clamp(6.0, 9.0);
                hp.text(pos2(kr.center().x, kr.bottom() - 1.0), egui::Align2::CENTER_BOTTOM, letter, egui::FontId::proportional(fs), tc);
                hp.text(pos2(kr.center().x, kr.top() + 1.0), egui::Align2::CENTER_TOP, oct, egui::FontId::proportional(fs), tc);
            }
            let lane = Rect::from_min_size(pos2(x, body.top()), vec2(g.cw - 1.0, body.height()));
            p.rect_filled(lane, CornerRadius::ZERO, if !ins { Color32::from_rgb(24, 26, 31) } else if black { Color32::from_rgb(30, 33, 41) } else { Color32::from_rgb(36, 40, 50) });
        }
        Self::time_lines(&p, g, unit, plen);
        // rectangles des notes visibles
        let pat = &self.project.tracks[ti].patterns[self.sel_pattern];
        let mut rects: Vec<(usize, Rect)> = Vec::new();
        for (i, n) in pat.notes.iter().enumerate() {
            let Some(c) = col_of(n.key as i32) else { continue };
            let nr = Rect::from_min_size(pos2(g.x(c) + 1.0, g.y(n.start)), vec2(g.cw - 3.0, (n.len as f32 * g.ppt).max(3.0)));
            if !nr.intersects(body) {
                continue;
            }
            p.rect_filled(nr, CornerRadius::same(2), tcol.gamma_multiply(0.45 + 0.55 * n.vel));
            if self.sel_notes.contains(&i) {
                p.rect_stroke(nr, CornerRadius::same(2), Stroke::new(1.5_f32, Color32::WHITE), egui::StrokeKind::Inside);
            } else if !in_scale(self.project.key, self.project.scale, n.key as i32) {
                widgets::stroke_rect(&p, nr, Color32::from_rgb(255, 80, 80));
            }
            rects.push((i, nr));
        }
        // la note dessinée en dernier est au-dessus : on la teste en premier ; bord bas = longueur
        let note_at = |pos: Pos2| rects.iter().rev().find(|(_, r)| r.contains(pos)).map(|(i, r)| (*i, pos.y > r.bottom() - 6.0));
        Self::playhead_line(&p, g, playhead);
        self.marquee(&p, ui);
        match (self.roll_drag, resp.hover_pos().and_then(note_at)) {
            (RollDrag::Move { .. }, _) => ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing),
            (RollDrag::Resize { .. }, _) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical),
            (RollDrag::None, Some((_, true))) => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical),
            (RollDrag::None, Some((_, false))) => ui.ctx().set_cursor_icon(egui::CursorIcon::Grab),
            _ => {}
        }
        // ----- interactions -----
        let mods = ui.input(|i| i.modifiers);
        let multi = mods.command || mods.shift;
        let col_at = |pos: Pos2| g.col(pos.x);
        let key_at = |pos: Pos2| -> Option<i32> { keys.get(col_at(pos).max(0) as usize).copied() };
        let tick_at = |pos: Pos2| -> i64 { (g.tick(pos.y) as i64).clamp(0, plen - 1) };
        let snap = |t: i64| (t as f64 / unit as f64).round() as i64 * unit;
        let ceil_u = |t: i64| (t + unit - 1) / unit * unit;
        // clavier : écouter la touche
        if hresp.drag_started() || hresp.clicked() {
            if let Some(k) = hresp.interact_pointer_pos().and_then(key_at) {
                self.audition(ti, k as u8, 0.85);
            }
        }
        if (hresp.drag_stopped() || hresp.clicked()) && self.roll_drag == RollDrag::None {
            self.end_gesture(ti);
        }
        if resp.secondary_clicked() {
            self.focus = Focus::Notes;
            if let Some(pos) = resp.interact_pointer_pos() {
                self.ctx_tick = tick_at(pos) / unit * unit;
                if let Some((i, _)) = note_at(pos) {
                    if !self.sel_notes.contains(&i) {
                        self.sel_notes = vec![i];
                    }
                }
            }
        }
        resp.context_menu(|ui| self.notes_menu(ui));
        let started = resp.drag_started_by(egui::PointerButton::Primary);
        if (started || resp.clicked()) && self.roll_drag == RollDrag::None {
            let pos = if started { ui.input(|i| i.pointer.press_origin()) } else { resp.interact_pointer_pos() };
            if let Some(pos) = pos {
                self.focus = Focus::Notes;
                let t0 = tick_at(pos);
                let c0 = col_at(pos);
                match (note_at(pos), multi, started) {
                    // Ctrl/Maj + clic : ajoute ou retire de la sélection
                    (Some((i, _)), true, false) => {
                        if let Some(k) = self.sel_notes.iter().position(|&x| x == i) {
                            self.sel_notes.remove(k);
                        } else {
                            self.sel_notes.push(i);
                        }
                    }
                    (Some((i, edge)), _, _) => {
                        if !self.sel_notes.contains(&i) {
                            if !multi {
                                self.sel_notes.clear();
                            }
                            self.sel_notes.push(i);
                        } else if !started && !multi {
                            self.sel_notes = vec![i];
                        }
                        if started {
                            self.snapshot_sel(ti, Some(i));
                            self.roll_drag = if edge { RollDrag::Resize { tick: t0 } } else { RollDrag::Move { tick: t0, row: c0 } };
                            let n = self.project.tracks[ti].patterns[self.sel_pattern].notes[i].clone();
                            self.audition(ti, n.key, n.vel);
                        }
                    }
                    // glisser dans le vide : rectangle de sélection (Ctrl/Maj : ajoute)
                    (None, _, true) => {
                        if !multi {
                            self.sel_notes.clear();
                        }
                        self.snapshot_sel(ti, None);
                        self.roll_drag = RollDrag::Marquee { from: pos, add: multi };
                    }
                    (None, true, false) => {}
                    // clic dans le vide : nouvelle note (l'allonger en tirant son bord bas)
                    (None, false, false) => {
                        if let Some(k) = key_at(pos) {
                            let start = t0 / unit * unit;
                            let n = Note { start, len: unit, key: k as u8, vel: self.new_vel };
                            let pat = &mut self.project.tracks[ti].patterns[self.sel_pattern];
                            pat.notes.push(n.clone());
                            let idx = pat.notes.len() - 1;
                            self.sel_notes = vec![idx];
                            self.drag_orig = vec![(idx, n)];
                            self.roll_drag = RollDrag::Resize { tick: t0 };
                            self.audition(ti, k as u8, self.new_vel);
                        }
                    }
                }
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = resp.interact_pointer_pos() {
                let orig = self.drag_orig.clone();
                match self.roll_drag {
                    RollDrag::Resize { tick } => {
                        let dlen = ceil_u(tick_at(pos)) - ceil_u(tick);
                        self.project.tracks[ti].patterns[self.sel_pattern].resize_notes(&orig, dlen, unit);
                    }
                    RollDrag::Move { tick, row } => {
                        let dt = snap(tick_at(pos) - tick);
                        self.project.tracks[ti].patterns[self.sel_pattern].move_notes(&orig, dt, col_at(pos) - row, keys);
                        if let Some((i, _)) = orig.first() {
                            if let Some(n) = self.project.tracks[ti].patterns[self.sel_pattern].notes.get(*i).cloned() {
                                self.audition(ti, n.key, n.vel);
                            }
                        }
                    }
                    RollDrag::Marquee { from, add } => {
                        let r = Rect::from_two_pos(from, pos);
                        // notes hors écran comprises : on teste en ticks et colonnes
                        let (t_a, t_b) = (tick_at(r.left_top()), tick_at(r.right_bottom()));
                        let (c_a, c_b) = (col_at(r.left_top()), col_at(r.right_bottom()));
                        let mut sel: Vec<usize> = if add { orig.iter().map(|(i, _)| *i).collect() } else { Vec::new() };
                        for (i, n) in self.project.tracks[ti].patterns[self.sel_pattern].notes.iter().enumerate() {
                            let Some(nc) = col_of(n.key as i32) else { continue };
                            if nc >= c_a && nc <= c_b && n.start <= t_b && n.start + n.len > t_a && !sel.contains(&i) {
                                sel.push(i);
                            }
                        }
                        self.sel_notes = sel;
                    }
                    RollDrag::None => {}
                }
            }
        }
        if resp.drag_stopped() || resp.clicked() || (!ui.input(|i| i.pointer.primary_down()) && (self.roll_drag != RollDrag::None || self.drag_key.is_some())) {
            self.end_gesture(ti);
        }
    }

    /// Colonne de vélocité, alignée sur le temps de l'éditeur.
    fn velocity_lane(&mut self, ui: &mut Ui, ti: usize, rect: Rect, g: VGeo, unit: i64, is_kit: bool) {
        let resp = ui.interact(rect, Id::new("vel_lane"), Sense::click_and_drag());
        if resp.hovered() {
            self.set_hint(HINT_VEL);
        }
        let p = ui.painter_at(rect);
        let w = rect.width() - 6.0;
        p.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(18, 20, 25));
        let tcol = col(self.project.tracks[ti].color);
        let sp = self.sel_pad as u8;
        let sel = self.sel_notes.clone();
        let rh = (unit as f32 * g.ppt).min(10.0).max(3.0);
        let pat = &mut self.project.tracks[ti].patterns[self.sel_pattern];
        // avec une sélection : seulement les notes sélectionnées ; sur un kit sans sélection : le pad choisi
        let shown = |i: usize, n: &Note| if !sel.is_empty() { sel.contains(&i) } else { !is_kit || n.key == sp };
        for (i, n) in pat.notes.iter().enumerate() {
            if !shown(i, n) {
                continue;
            }
            let y = g.y(n.start) + 1.0;
            if y < rect.top() - rh || y > rect.bottom() {
                continue;
            }
            let c = if sel.contains(&i) { Color32::WHITE } else { tcol };
            p.rect_filled(Rect::from_min_size(pos2(rect.left() + 3.0, y), vec2(n.vel * w, rh - 1.0)), CornerRadius::same(1), c);
        }
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() {
                let v = ((pos.x - rect.left() - 3.0) / w).clamp(0.05, 1.0);
                for (i, n) in pat.notes.iter_mut().enumerate() {
                    if !shown(i, n) {
                        continue;
                    }
                    let y = g.y(n.start);
                    if !sel.is_empty() || (pos.y >= y - 2.0 && pos.y < y + (unit as f32 * g.ppt).max(6.0)) {
                        n.vel = v;
                    }
                }
                self.new_vel = v;
            }
        }
    }

    /// Choix de la cible d'automation (colonne de gauche).
    fn auto_settings(&mut self, ui: &mut Ui, ti: usize) {
        let scene_now = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let tid = self.project.tracks[ti].id;
        let nclip = self.project.tracks[ti].autos.len();
        let active = self.project.scenes.get(scene_now).and_then(|s| s.auto_for(tid));
        ui.label(RichText::new("AUTOMATION").small().strong().color(MODC)).on_hover_text("Clips d'automation : chacun s'active ou se coupe par scène, comme les patterns");
        let mut act: Option<(usize, &'static str)> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(3.0, 3.0);
            for c in 0..nclip {
                let on = active == Some(c);
                let txt = RichText::new(format!("A{}", c + 1)).color(if on { MODC } else { widgets::TEXT });
                let r = ui.selectable_label(self.sel_auto == c, txt).on_hover_text(if on { "Actif dans cette scène · clic droit : menu" } else { "Clic : afficher et activer dans cette scène · clic droit : menu" });
                if r.clicked() {
                    act = Some((c, "pick"));
                }
                r.context_menu(|ui| {
                    if on {
                        if ui.button("Couper dans cette scène").clicked() {
                            act = Some((c, "off"));
                            ui.close_menu();
                        }
                    } else if ui.button("Activer dans cette scène").clicked() {
                        act = Some((c, "pick"));
                        ui.close_menu();
                    }
                    if ui.button("Dupliquer").clicked() {
                        act = Some((c, "dup"));
                        ui.close_menu();
                    }
                    if ui.button("🗑 Supprimer").clicked() {
                        act = Some((c, "del"));
                        ui.close_menu();
                    }
                });
            }
            if nclip < MAX_PATTERNS && ui.small_button("➕").on_hover_text("Nouveau clip d'automation, actif dans cette scène").clicked() {
                act = Some((0, "new"));
            }
            if active.is_some() && ui.small_button("∅").on_hover_text("Aucune automation dans cette scène").clicked() {
                act = Some((0, "none"));
            }
        });
        if let Some((c, a)) = act {
            match a {
                "pick" => {
                    self.sel_auto = c;
                    if let Some(s) = self.project.scenes.get_mut(scene_now) {
                        s.set_auto(tid, Some(c));
                    }
                }
                "off" | "none" => {
                    if let Some(s) = self.project.scenes.get_mut(scene_now) {
                        s.set_auto(tid, None);
                    }
                }
                "dup" => {
                    if let Some(n) = self.project.duplicate_auto(ti, c) {
                        self.sel_auto = n;
                    }
                }
                "del" => {
                    self.project.delete_auto(ti, c);
                    self.sel_auto = self.sel_auto.saturating_sub(usize::from(self.sel_auto >= c && self.sel_auto > 0));
                }
                "new" => {
                    self.new_auto_clip(ti);
                }
                _ => {}
            }
        }
        let nclip = self.project.tracks[ti].autos.len();
        if nclip == 0 {
            ui.label(RichText::new("Aucun clip. ➕ pour en créer un, ou clic droit sur un bouton → Automatiser.").small().color(DIM));
            return;
        }
        self.sel_auto = self.sel_auto.min(nclip - 1);
        let ci = self.sel_auto;
        let active = self.project.scenes.get(scene_now).and_then(|s| s.auto_for(tid));
        if active != Some(ci) {
            ui.label(RichText::new(format!("A{} ne joue pas dans cette scène (clic sur A{} pour l'activer)", ci + 1, ci + 1)).small().color(Color32::from_rgb(255, 170, 80)));
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mesures").small().color(DIM));
            let cur = self.project.tracks[ti].autos[ci].bars;
            for b in [1u32, 2, 4, 8] {
                if ui.selectable_label(cur == b, b.to_string()).on_hover_text("Longueur du clip (il boucle sur cette longueur)").clicked() && b != cur {
                    self.project.tracks[ti].autos[ci].set_bars(b);
                }
            }
            let mut n = cur;
            if ui.add(egui::DragValue::new(&mut n).range(1..=8)).on_hover_text("Nombre de mesures au choix, de 1 à 8").changed() && n != cur {
                self.project.tracks[ti].autos[ci].set_bars(n);
            }
        });
        let mut tgt = self.auto_target;
        egui::ComboBox::from_id_salt("autot").width(180.0).height(400.0).selected_text(tgt.label_for(&self.project.tracks[ti])).show_ui(ui, |ui| {
            let tr = &self.project.tracks[ti];
            for t in AutoTarget::all_for(tr) {
                ui.selectable_value(&mut tgt, t, t.label_for(tr));
            }
        });
        self.auto_target = tgt;
        let clip = &mut self.project.tracks[ti].autos[ci];
        let exists = clip.lane(tgt).is_some();
        let mut create = false;
        if exists {
            if ui.small_button("Supprimer la lane").clicked() {
                clip.lanes.retain(|l| l.target != tgt);
            }
        } else if ui.small_button("➕ Créer la lane").on_hover_text("Elle s'affiche en courbe sur la grille").clicked() {
            create = true;
        }
        let used: Vec<AutoTarget> = clip.lanes.iter().map(|l| l.target).collect();
        let used: Vec<(AutoTarget, String)> = used.into_iter().map(|u| (u, u.label_for(&self.project.tracks[ti]))).collect();
        for (k, (u, ul)) in used.into_iter().enumerate() {
            let c = lane_color(k);
            if ui.selectable_label(u == self.auto_target, RichText::new(format!("● {ul}")).small().color(c)).on_hover_text("Éditer cette courbe").clicked() {
                self.auto_target = u;
            }
        }
        ui.checkbox(&mut self.auto_draw, "✏ Dessiner sur la grille").on_hover_text("La souris dessine la courbe choisie au lieu des notes (gauche = 0, droite = max)");
        if create {
            self.add_auto_lane(ti, self.auto_target);
        }
    }

    /// Colonne d'automation : la courbe choisie, une barre par double-croche ; glisser horizontalement pour la régler.
    fn auto_lane(&mut self, ui: &mut Ui, ti: usize, rect: Rect, g: VGeo) {
        let resp = ui.interact(rect, Id::new("auto_lane"), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(18, 20, 25));
        let tgt = self.auto_target;
        let ci = self.sel_auto;
        let exists = self.project.tracks[ti].autos.get(ci).is_some_and(|c| c.lane(tgt).is_some());
        if resp.hovered() {
            self.set_hint(if exists { "Automation : glisser vers la droite = plus fort (ou ✏ pour dessiner sur la grille)" } else { "Automation : ➕ un clip à gauche puis « Créer la lane », ou clic droit sur un bouton → Automatiser" });
        }
        let Some(lane) = self.project.tracks[ti].autos.get_mut(ci).and_then(|c| c.lanes.iter_mut().find(|l| l.target == tgt)) else { return };
        let n = lane.values.len().max(1);
        let step = BAR / AUTO_STEPS_PER_BAR as i64;
        let w = rect.width() - 4.0;
        let steps_vis = ((g.t0 + rect.height() / g.ppt) as i64 / step + 1).max(0) as usize;
        for i in (g.t0.max(0.0) as i64 / step) as usize..steps_vis {
            let y = g.y(i as i64 * step);
            if y > rect.bottom() {
                break;
            }
            let v = lane.values[i % n];
            let r = Rect::from_min_size(pos2(rect.left() + 2.0, y + 0.5), vec2(v * w, (step as f32 * g.ppt - 1.0).max(1.0)));
            p.rect_filled(r, CornerRadius::same(1), MODC.gamma_multiply(if i < n { 0.75 } else { 0.35 }));
        }
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() {
                let i = (g.tick(pos.y).max(0.0) as i64 / step) as usize % n;
                lane.values[i] = ((pos.x - rect.left() - 2.0) / w).clamp(0.0, 1.0);
            }
        }
    }

    /// Courbes du clip d'automation affiché, en surimpression sur la grille ;
    /// en mode ✏, la souris dessine la courbe choisie.
    fn auto_overlay(&mut self, ui: &mut Ui, ti: usize, g: VGeo, plen: i64) {
        let body = g.body;
        let scene_now = self.audio.as_ref().map(|a| a.shared.scene.load(Ordering::Relaxed)).unwrap_or(0);
        let tid = self.project.tracks[ti].id;
        let ci = self.sel_auto;
        let active = self.project.scenes.get(scene_now).and_then(|s| s.auto_for(tid)) == Some(ci);
        if self.auto_draw {
            let resp = ui.interact(body, Id::new("auto_draw"), Sense::click_and_drag());
            if resp.hovered() {
                self.set_hint("✏ Automation : glisser = dessiner la courbe (gauche = 0, droite = max) · décocher ✏ pour revenir aux notes");
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
            }
            let tgt = self.auto_target;
            if self.project.tracks[ti].autos.get(ci).is_some_and(|c| c.lane(tgt).is_none()) && (resp.drag_started() || resp.clicked()) {
                self.add_auto_lane(ti, tgt);
            }
            let last_id = Id::new("auto_draw_last");
            if resp.drag_started() || resp.clicked() {
                ui.data_mut(|d| d.remove::<(i64, f32)>(last_id));
            }
            if let (Some(pos), true) = (resp.interact_pointer_pos(), resp.dragged() || resp.clicked()) {
                if let Some(lane) = self.project.tracks[ti].autos.get_mut(ci).and_then(|c| c.lanes.iter_mut().find(|l| l.target == tgt)) {
                    let n = lane.values.len().max(1) as i64;
                    let step = BAR / AUTO_STEPS_PER_BAR as i64;
                    let i = ((g.tick(pos.y).max(0.0) as i64 / step).clamp(0, plen / step - 1)) % n;
                    let v = ((pos.x - body.left()) / body.width()).clamp(0.0, 1.0);
                    // relie au point précédent : pas de trous quand la souris va vite
                    let last: Option<(i64, f32)> = ui.data(|d| d.get_temp(last_id));
                    match last {
                        Some((j, w)) if j != i && (j - i).abs() < n => {
                            let (a, b) = if j < i { (j, i) } else { (i, j) };
                            for k in a..=b {
                                let f = (k - j) as f32 / (i - j) as f32;
                                lane.values[k as usize] = w + (v - w) * f;
                            }
                        }
                        _ => lane.values[i as usize] = v,
                    }
                    ui.data_mut(|d| d.insert_temp(last_id, (i, v)));
                }
            }
        }
        let tr = &self.project.tracks[ti];
        let Some(clip) = tr.autos.get(ci) else { return };
        let p = ui.painter_at(body);
        let clen = clip.len_ticks();
        let t_end = (g.t0 + body.height() / g.ppt).min(plen as f32);
        let dt = (BAR / AUTO_STEPS_PER_BAR as i64 / 2) as f32;
        for (k, lane) in clip.lanes.iter().enumerate() {
            let sel = lane.target == self.auto_target;
            let base = lane_color(k);
            let c = if active { base } else { base.gamma_multiply(0.45) };
            let mut pts = Vec::new();
            let mut t = (g.t0 / dt).floor() * dt;
            while t <= t_end + dt {
                let tt = t.min(plen as f32);
                let v = lane.value_at(tt as f64 % clen as f64);
                pts.push(pos2(body.left() + v * body.width(), g.y(tt as i64)));
                t += dt;
            }
            if sel && pts.len() > 1 {
                // zone remplie depuis la gauche : on voit d'un coup d'œil l'intensité
                for w in pts.windows(2) {
                    let r = Rect::from_min_max(pos2(body.left(), w[0].y), pos2(w[0].x.max(w[1].x), w[1].y));
                    p.rect_filled(r, CornerRadius::ZERO, c.gamma_multiply(0.10));
                }
            }
            p.add(egui::Shape::line(pts.clone(), Stroke::new(if sel { 2.5_f32 } else { 1.5_f32 }, c)));
            if let Some(first) = pts.iter().find(|q| q.y >= body.top() + 2.0) {
                let label = format!("A{} · {}{}", ci + 1, lane.target.label_for(tr), if active { "" } else { " (inactif ici)" });
                let tp = pos2((first.x + 6.0).min(body.right() - 120.0), body.top() + 2.0 + k as f32 * 13.0);
                p.text(tp, egui::Align2::LEFT_TOP, label, egui::FontId::proportional(if sel { 11.5 } else { 10.0 }), c);
            }
        }
    }

    fn scenes_ui(&mut self, ui: &mut Ui) {
        let (playing, cur, queued, tick, rep) = match &self.audio {
            Some(a) => (
                a.shared.playing.load(Ordering::Relaxed),
                a.shared.scene.load(Ordering::Relaxed),
                a.shared.queued.load(Ordering::Relaxed),
                a.shared.scene_tick.load(Ordering::Relaxed),
                a.shared.rep.load(Ordering::Relaxed),
            ),
            None => (false, 0, usize::MAX, 0, 0),
        };
        let tracks: Vec<(u32, String, [u8; 3], Vec<Pattern>, usize)> = self.project.tracks.iter().map(|t| (t.id, t.name.clone(), t.color, t.patterns.clone(), t.autos.len())).collect();
        let dragging = egui::DragAndDrop::payload::<DragItem>(ui.ctx()).map(|d| *d);
        let mut action: Option<(usize, &'static str)> = None;
        let mut moved: Option<(usize, usize)> = None;
        let mut cycle: Option<(usize, u32)> = None;
        let mut hold_click: Option<usize> = None;
        let nsc = self.project.scenes.len();
        self.sel_scene = self.sel_scene.min(nsc.saturating_sub(1));
        if let Some(si) = self.rename_scene.take() {
            self.scene_edit = Some(si);
            ui.memory_mut(|m| m.request_focus(Id::new(("scn_name", si))));
        }
        let blink = (ui.input(|i| i.time) * 3.0).sin() > 0.0;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new("SCÈNES").strong().color(ACCENT));
                ui.label(RichText::new("ordre =\nmorceau").small().color(DIM));
            });
            egui::ScrollArea::horizontal().id_salt("scn").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for si in 0..nsc {
                        let len_bars = self.project.scenes[si].len_bars(&self.project.tracks);
                        let is_cur = si == cur;
                        let (rect, card) = ui.allocate_exact_size(vec2(132.0, 106.0), Sense::click_and_drag());
                        card.dnd_set_drag_payload(DragItem::Scene(si));
                        let s = &self.project.scenes[si];
                        let stroke = if is_cur && playing {
                            Stroke::new(2.0_f32, ACCENT)
                        } else if queued == si {
                            Stroke::new(2.0_f32, if blink { MODC } else { Color32::from_gray(60) })
                        } else if si == self.sel_scene && self.focus == Focus::Scenes {
                            Stroke::new(1.5_f32, Color32::from_gray(170))
                        } else {
                            Stroke::new(1.0_f32, Color32::from_gray(50))
                        };
                        let p = ui.painter_at(rect);
                        p.rect_filled(rect, CornerRadius::same(6), PANEL2);
                        p.rect_stroke(rect, CornerRadius::same(6), stroke, egui::StrokeKind::Inside);
                        let name_r = Rect::from_min_size(rect.min + vec2(6.0, 4.0), vec2(rect.width() - 58.0, 16.0));
                        // 🔁 : boucler cette scène
                        let hold_r = Rect::from_center_size(pos2(rect.right() - 38.0, name_r.center().y), vec2(20.0, 18.0));
                        let hr = ui.interact(hold_r, Id::new(("scn_hold", si)), Sense::click());
                        if hr.clicked() {
                            hold_click = Some(si);
                        }
                        let hold_col = if s.hold { MODC } else if hr.hovered() { widgets::TEXT } else { Color32::from_gray(75) };
                        if self.scene_edit != Some(si) {
                            let name: String = s.name.chars().take(16).collect();
                            p.text(name_r.left_center(), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(12.0), if is_cur && playing { ACCENT } else { widgets::TEXT });
                        }
                        p.text(pos2(rect.right() - 6.0, name_r.center().y), egui::Align2::RIGHT_CENTER, if s.hold { "∞".to_string() } else { format!("×{}", s.repeats) }, egui::FontId::proportional(11.0), if s.hold { MODC } else { DIM });
                        if s.hold {
                            p.rect_filled(hold_r, CornerRadius::same(3), MODC.gamma_multiply(0.25));
                        }
                        p.text(hold_r.center(), egui::Align2::CENTER_CENTER, "🔁", egui::FontId::proportional(12.0), hold_col);
                        hr.on_hover_text(if s.hold { "Scène bouclée : elle tourne jusqu'à ⏭ · clic : reprendre l'enchaînement" } else { "Boucler cette scène (même en mode Morceau)" });
                        p.text(rect.min + vec2(6.0, 22.0), egui::Align2::LEFT_TOP, format!("{} mes.{}{}", len_bars, if s.bars.is_some() { "" } else { " auto" }, if s.start > 0 { format!(" · dès {}", s.start + 1) } else { String::new() }), egui::FontId::proportional(9.5), DIM);
                        // une bande par piste : pleine (couleur de la piste) si un pattern joue, vide sinon
                        let rows_r = Rect::from_min_max(rect.min + vec2(6.0, 36.0), rect.max - vec2(6.0, 8.0));
                        let nt = tracks.len().max(1);
                        let bh = (rows_r.height() / nt as f32).min(12.0);
                        let mut row_rects = Vec::new();
                        for (k, (id, _, c, pats, _)) in tracks.iter().enumerate() {
                            let r = Rect::from_min_size(pos2(rows_r.left(), rows_r.top() + k as f32 * bh), vec2(rows_r.width(), (bh - 1.5).max(1.0)));
                            row_rects.push((r, *id));
                            match s.pattern_for(*id).and_then(|pi| pats.get(pi).map(|pt| (pi, pt))) {
                                Some((pi, pt)) => {
                                    p.rect_filled(r, CornerRadius::same(2), col(*c).gamma_multiply(0.85));
                                    // aperçu des notes, sur la longueur de la scène
                                    let sl = len_bars as f32 * BAR as f32;
                                    let plen = pt.len_ticks();
                                    let mut base = 0;
                                    while (base as f32) < sl {
                                        for n in &pt.notes {
                                            let x = r.left() + (base + n.start) as f32 / sl * r.width();
                                            if x < r.right() {
                                                p.line_segment([pos2(x, r.top() + 1.0), pos2(x, r.bottom() - 1.0)], Stroke::new(1.0_f32, Color32::from_black_alpha(110)));
                                            }
                                        }
                                        base += plen;
                                    }
                                    if bh >= 9.0 {
                                        p.text(r.right_center() - vec2(2.0, 0.0), egui::Align2::RIGHT_CENTER, format!("P{}", pi + 1), egui::FontId::proportional(8.0), Color32::from_black_alpha(200));
                                    }
                                }
                                None => {
                                    p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0_f32, Color32::from_gray(48)), egui::StrokeKind::Inside);
                                }
                            }
                            // automation active : trait violet sous la bande
                            if s.auto_for(*id).is_some() {
                                p.line_segment([pos2(r.left(), r.bottom()), pos2(r.right(), r.bottom())], Stroke::new(2.0_f32, MODC));
                            }
                        }
                        if is_cur && playing {
                            let frac = (tick as f32 / (len_bars as f32 * BAR as f32)).clamp(0.0, 1.0);
                            let pr = Rect::from_min_size(pos2(rect.left() + 6.0, rect.bottom() - 5.0), vec2((rect.width() - 12.0) * frac, 3.0));
                            p.rect_filled(pr, CornerRadius::same(1), ACCENT);
                            p.text(pos2(rect.right() - 6.0, rect.top() + 22.0), egui::Align2::RIGHT_TOP, format!("{}/{}", rep + 1, s.repeats), egui::FontId::proportional(9.5), ACCENT);
                        }
                        if self.scene_edit == Some(si) {
                            let s = &mut self.project.scenes[si];
                            let r = ui.put(name_r, egui::TextEdit::singleline(&mut s.name).id(Id::new(("scn_name", si))));
                            if r.lost_focus() {
                                self.scene_edit = None;
                            }
                        }
                        if card.hovered() {
                            self.set_hint(HINT_SCENE);
                            if let Some(pos) = ui.ctx().pointer_latest_pos() {
                                if let Some((_, id)) = row_rects.iter().find(|(r, _)| r.contains(pos)) {
                                    let name = tracks.iter().find(|t| t.0 == *id).map(|t| t.1.clone()).unwrap_or_default();
                                    card.clone().on_hover_text(format!("{name} : clic = pattern suivant (— = muette)"));
                                }
                            }
                        }
                        if card.clicked() {
                            self.sel_scene = si;
                            self.focus = Focus::Scenes;
                            let pos = card.interact_pointer_pos();
                            match pos.and_then(|pos| row_rects.iter().find(|(r, _)| r.contains(pos))) {
                                Some((_, id)) => cycle = Some((si, *id)),
                                None => action = Some((si, "play")),
                            }
                        }
                        if card.secondary_clicked() {
                            self.sel_scene = si;
                            self.focus = Focus::Scenes;
                        }
                        if card.double_clicked() {
                            action = Some((si, "rename"));
                        }
                        card.context_menu(|ui| {
                            let s = &mut self.project.scenes[si];
                            ui.horizontal(|ui| {
                                ui.label("Passages ×");
                                ui.add(egui::DragValue::new(&mut s.repeats).range(1..=64));
                            });
                            ui.menu_button("Pattern / automation par piste", |ui| {
                                for (id, name, _, pats, nauto) in &tracks {
                                    ui.horizontal(|ui| {
                                        ui.label(name);
                                        let mut cur_p = s.pattern_for(*id);
                                        let txt = cur_p.map(|p| format!("P{}", p + 1)).unwrap_or_else(|| "—".into());
                                        egui::ComboBox::from_id_salt(("scp", si, *id)).width(48.0).selected_text(txt).show_ui(ui, |ui| {
                                            ui.selectable_value(&mut cur_p, None, "—");
                                            for p in 0..pats.len() {
                                                ui.selectable_value(&mut cur_p, Some(p), format!("P{}", p + 1));
                                            }
                                        });
                                        if cur_p != s.pattern_for(*id) {
                                            s.set_pattern(*id, cur_p);
                                        }
                                        if *nauto > 0 {
                                            let mut cur_a = s.auto_for(*id);
                                            let txt = cur_a.map(|c| format!("A{}", c + 1)).unwrap_or_else(|| "—".into());
                                            egui::ComboBox::from_id_salt(("sca", si, *id)).width(48.0).selected_text(RichText::new(txt).color(MODC)).show_ui(ui, |ui| {
                                                ui.selectable_value(&mut cur_a, None, "— (pas d'automation)");
                                                for c in 0..*nauto {
                                                    ui.selectable_value(&mut cur_a, Some(c), format!("A{}", c + 1));
                                                }
                                            });
                                            if cur_a != s.auto_for(*id) {
                                                s.set_auto(*id, cur_a);
                                            }
                                        }
                                    });
                                }
                            });
                            ui.separator();
                            scene_menu(ui, s, si, &mut action);
                        });
                        if let Some(DragItem::Scene(from)) = dragging {
                            if from != si && card.dnd_hover_payload::<DragItem>().is_some() {
                                let after = ui.ctx().pointer_latest_pos().map(|p| p.x > rect.center().x).unwrap_or(false);
                                let x = if after { rect.right() + 2.0 } else { rect.left() - 2.0 };
                                ui.painter().line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(3.0_f32, ACCENT));
                            }
                        }
                        if let Some(d) = card.dnd_release_payload::<DragItem>() {
                            if let DragItem::Scene(from) = *d {
                                if from != si {
                                    let after = ui.ctx().pointer_latest_pos().map(|p| p.x > rect.center().x).unwrap_or(false);
                                    moved = Some((from, if after { si + 1 } else { si }));
                                }
                            }
                        }
                    }
                    if nsc < MAX_SCENES {
                        let (rect, add) = ui.allocate_exact_size(vec2(56.0, 106.0), Sense::click());
                        let p = ui.painter_at(rect);
                        p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, Color32::from_gray(if add.hovered() { 120 } else { 60 })), egui::StrokeKind::Inside);
                        p.text(rect.center(), egui::Align2::CENTER_CENTER, "➕", egui::FontId::proportional(20.0), DIM);
                        if add.on_hover_text("Nouvelle scène (copie de la scène en cours)").clicked() {
                            let mut s = self.project.scenes.get(cur).cloned().unwrap_or_default();
                            s.name = format!("Scène {}", self.project.scenes.len() + 1);
                            self.project.scenes.push(s);
                            self.sel_scene = self.project.scenes.len() - 1;
                            self.focus = Focus::Scenes;
                        }
                    }
                });
            });
        });
        if let Some(si) = hold_click {
            if let Some(s) = self.project.scenes.get_mut(si) {
                s.hold = !s.hold;
            }
        }
        if let Some((si, id)) = cycle {
            let np = tracks.iter().find(|t| t.0 == id).map(|t| t.3.len()).unwrap_or(0);
            let s = &mut self.project.scenes[si];
            let next = match s.pattern_for(id) {
                None if np > 0 => Some(0),
                Some(p) if p + 1 < np => Some(p + 1),
                _ => None,
            };
            s.set_pattern(id, next);
        }
        if let Some((from, to)) = moved {
            self.move_scene(from, to);
            self.focus = Focus::Scenes;
        }
        if let Some((si, a)) = action {
            self.sel_scene = si;
            self.focus = Focus::Scenes;
            match a {
                "play" => self.play_scene(si),
                "rename" => {
                    self.scene_edit = Some(si);
                    ui.memory_mut(|m| m.request_focus(Id::new(("scn_name", si))));
                }
                "dup" => self.duplicate_scene(si),
                "up" if si > 0 => self.move_scene(si, si - 1),
                "down" if si + 1 < nsc => self.move_scene(si, si + 2),
                "del" => self.delete_scene(si),
                _ => {}
            }
        }
    }

    /// Sons de la bibliothèque à glisser vers les pads et les pistes.
    fn sounds_ui(&mut self, ui: &mut Ui) {
        ui.add(egui::TextEdit::singleline(&mut self.snd_filter).hint_text("🔍 Rechercher").desired_width(ui.available_width()));
        ui.horizontal_wrapped(|ui| {
            let mut view = self.settings.lib_view;
            ui.selectable_value(&mut view, LibView::Essentiels, RichText::new("Essentiels").small());
            ui.selectable_value(&mut view, LibView::Favoris, RichText::new("♥").small()).on_hover_text("Favoris");
            ui.selectable_value(&mut view, LibView::Tout, RichText::new("Tout").small());
            if view != self.settings.lib_view {
                self.settings.lib_view = view;
                self.settings.save();
            }
            let mut cat = self.lib_cat.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("snd_cat")
                .width(90.0)
                .selected_text(RichText::new(if cat.is_empty() { "Catégorie" } else { cat.as_str() }).small())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut cat, String::new(), "Toutes");
                    for c in crate::library::CATEGORIES {
                        ui.selectable_value(&mut cat, c.to_string(), *c);
                    }
                });
            self.lib_cat = if cat.is_empty() { None } else { Some(cat) };
        });
        ui.label(RichText::new("Clic : écouter · glisser sur un pad ou une piste").small().color(DIM));
        let shown = self.lib_visible(self.lib_cat.as_deref(), &[], &self.snd_filter.clone());
        let kit_sel = self.project.tracks.get(self.sel_track).map(|t| t.is_kit()).unwrap_or(false);
        let mut act: Option<(usize, &'static str)> = None;
        let mut pad_pick: Option<(usize, usize)> = None;
        if shown.is_empty() {
            ui.label(RichText::new("Aucun son ici (essaie « Tout »).").small().color(DIM));
        }
        for i in shown {
            let it = &self.lib[i];
            let icon = if it.kind == LibKind::Instrument { "🎹" } else { "🔊" };
            let r = ui
                .horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(format!("{icon} {}", it.name))).selectable(false));
                    ui.add(egui::Label::new(RichText::new(&it.category).small().color(ACCENT)).selectable(false));
                })
                .response
                .interact(Sense::click_and_drag());
            if r.hovered() {
                ui.painter().rect_filled(r.rect.expand(1.0), CornerRadius::same(3), Color32::from_white_alpha(8));
                self.set_hint(HINT_SOUNDS);
            }
            r.dnd_set_drag_payload(DragItem::Lib(i));
            if r.clicked() {
                act = Some((i, "play"));
            }
            r.context_menu(|ui| {
                if ui.button("▶ Écouter").clicked() {
                    act = Some((i, "play"));
                    ui.close_menu();
                }
                if ui.button("➕ Nouvelle piste (ce son seul)").clicked() {
                    act = Some((i, "track"));
                    ui.close_menu();
                }
                if ui.button("🎵 Nouvelle piste sample mélodique").on_hover_text("Le son joué sur tout le clavier du piano roll").clicked() {
                    act = Some((i, "sampler"));
                    ui.close_menu();
                }
                if kit_sel && ui.button(format!("🔊 Sur le pad {} du kit sélectionné", self.sel_pad + 1)).clicked() {
                    act = Some((i, "pad"));
                    ui.close_menu();
                }
                ui.menu_button("🔊 Sur un pad…", |ui| {
                    let mut any = false;
                    for (ti, t) in self.project.tracks.iter().enumerate() {
                        let TrackKind::Kit { pads } = &t.kind else { continue };
                        any = true;
                        ui.menu_button(&t.name, |ui| {
                            for (p, pd) in pads.iter().enumerate() {
                                let label = if pd.sample.is_some() { format!("Pad {} · {}", p + 1, pd.name) } else { format!("Pad {} · vide", p + 1) };
                                if ui.button(label).clicked() {
                                    pad_pick = Some((ti, p));
                                    act = Some((i, "padto"));
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    if !any {
                        ui.label(RichText::new("Aucune piste kit").small().color(DIM));
                    }
                });
                if ui.button("🎹 Ouvrir dans Forge").clicked() {
                    act = Some((i, "forge"));
                    ui.close_menu();
                }
            });
        }
        if let Some((i, a)) = act {
            match a {
                "play" => self.lib_preview(i),
                "pad" => self.lib_to_pad(i, self.sel_track, self.sel_pad),
                "padto" => {
                    if let Some((ti, p)) = pad_pick {
                        self.lib_to_pad(i, ti, p);
                    }
                }
                "track" => self.lib_new_track(i),
                "sampler" => self.lib_new_sampler(i),
                "forge" => self.lib_open_forge(i),
                _ => {}
            }
        }
    }
}
