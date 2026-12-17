//! Onglet Bibliothèque : parcourir, écouter, renommer, supprimer, envoyer vers Forge ou Grid.

use crate::app::{App, Tab};
use crate::library::{self, LibKind, LibView, CATEGORIES};
use crate::seq::model::PADS;
use crate::ui::widgets::{ACCENT, DIM, PANEL, PANEL2};
use crate::util;
use egui::{CornerRadius, RichText, Ui};

impl App {
    pub fn library_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("BIBLIOTHÈQUE").strong().color(ACCENT));
            let total = self.lib.len();
            let mut view = self.settings.lib_view;
            ui.selectable_value(&mut view, LibView::Essentiels, "Essentiels")
                .on_hover_text("Une sélection courte par catégorie, plus tes favoris et les sons que tu as créés");
            ui.selectable_value(&mut view, LibView::Favoris, "♥ Favoris");
            ui.selectable_value(&mut view, LibView::Tout, format!("Tout voir ({total})"));
            if view != self.settings.lib_view {
                self.settings.lib_view = view;
                self.settings.save();
            }
            ui.add_space(8.0);
            ui.add(egui::TextEdit::singleline(&mut self.lib_filter).hint_text("🔍 Rechercher (toute la bibliothèque)").desired_width(230.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("📂 Ouvrir le dossier").clicked() {
                    let _ = std::process::Command::new("explorer").arg(util::library_dir()).spawn();
                }
                if ui.button("⟳").on_hover_text("Relire le dossier").clicked() {
                    self.refresh_library();
                }
            });
        });
        ui.add_space(4.0);
        let text = self.lib_filter.clone();
        let tags = self.lib_tags.clone();
        ui.horizontal_top(|ui| {
            // catégories (avec le nombre de sons dans la vue en cours)
            ui.vertical(|ui| {
                ui.set_width(150.0);
                let n_all = self.lib_visible(None, &tags, &text).len();
                if ui.selectable_label(self.lib_cat.is_none(), format!("Toutes  {n_all}")).clicked() {
                    self.lib_cat = None;
                }
                for c in CATEGORIES {
                    let n = self.lib_visible(Some(c), &tags, &text).len();
                    let sel = self.lib_cat.as_deref() == Some(*c);
                    if n == 0 && !sel {
                        continue;
                    }
                    let r = ui.add_sized([150.0, 20.0], egui::SelectableLabel::new(sel, format!("{c}  {n}")));
                    if r.clicked() {
                        self.lib_cat = if sel { None } else { Some(c.to_string()) };
                    }
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Les sons s'enregistrent depuis Forge (bouton « Bibliothèque »).").small().color(DIM));
            });
            ui.separator();
            ui.vertical(|ui| {
                // étiquettes présentes dans la sélection
                let base = self.lib_visible(self.lib_cat.as_deref(), &[], &text);
                let mut count: Vec<(String, usize)> = Vec::new();
                for &i in &base {
                    for t in &self.lib[i].tags {
                        match count.iter_mut().find(|(n, _)| n == t) {
                            Some(x) => x.1 += 1,
                            None => count.push((t.clone(), 1)),
                        }
                    }
                }
                count.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                count.truncate(12);
                if !count.is_empty() || !self.lib_tags.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        for (t, n) in &count {
                            let on = self.lib_tags.contains(t);
                            if ui.selectable_label(on, RichText::new(format!("{t} {n}")).small()).clicked() {
                                if on {
                                    self.lib_tags.retain(|x| x != t);
                                } else {
                                    self.lib_tags.push(t.clone());
                                }
                            }
                        }
                        if !self.lib_tags.is_empty() && ui.small_button("✖ étiquettes").clicked() {
                            self.lib_tags.clear();
                        }
                    });
                    ui.add_space(2.0);
                }
                let idx = self.lib_visible(self.lib_cat.as_deref(), &self.lib_tags.clone(), &text);
                if idx.is_empty() {
                    let hors = if self.settings.lib_view != LibView::Tout {
                        self.lib.iter().filter(|it| library::visible(it, LibView::Tout, self.lib_cat.as_deref(), &self.lib_tags, &text)).count()
                    } else {
                        0
                    };
                    ui.label(RichText::new("Aucun son ici.").color(DIM));
                    if hors > 0 && ui.button(format!("Voir les {hors} sons de « Tout voir »")).clicked() {
                        self.settings.lib_view = LibView::Tout;
                        self.settings.save();
                    }
                    return;
                }
                self.library_list(ui, idx);
            });
        });
    }

    fn library_list(&mut self, ui: &mut Ui, idx: Vec<usize>) {
        let kits: Vec<(usize, String)> = self.project.tracks.iter().enumerate().filter(|(_, t)| t.is_kit()).map(|(i, t)| (i, t.name.clone())).collect();
        let mut action: Option<(usize, &str, usize, usize)> = None;
        egui::ScrollArea::vertical().id_salt("lib").show(ui, |ui| {
            for (row, &i) in idx.iter().enumerate() {
                let it = self.lib[i].clone();
                let sel = self.lib_sel == Some(i);
                let stroke = if sel { egui::Stroke::new(1.5_f32, ACCENT) } else { egui::Stroke::NONE };
                let card = ui.scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                egui::Frame::new().fill(if row % 2 == 0 { PANEL } else { PANEL2 }).stroke(stroke).corner_radius(CornerRadius::same(4)).inner_margin(4.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.button("▶").on_hover_text("Écouter").clicked() {
                            action = Some((i, "play", 0, 0));
                        }
                        let heart = RichText::new(if it.fav { "♥" } else { "♡" }).color(if it.fav { ACCENT } else { DIM });
                        if ui.add(egui::Button::new(heart).frame(false)).on_hover_text(if it.fav { "Retirer des favoris" } else { "Ajouter aux favoris" }).clicked() {
                            action = Some((i, "fav", 0, 0));
                        }
                        let editing = matches!(&self.lib_rename, Some((j, _)) if *j == i);
                        if editing {
                            let mut done = false;
                            if let Some((_, s)) = &mut self.lib_rename {
                                let r = ui.add(egui::TextEdit::singleline(s).desired_width(200.0));
                                if r.lost_focus() {
                                    done = true;
                                }
                                r.request_focus();
                            }
                            if done {
                                action = Some((i, "rename", 0, 0));
                            }
                        } else {
                            let r = ui.add(egui::Label::new(RichText::new(&it.name).strong()).sense(egui::Sense::click()));
                            if r.clicked() {
                                self.lib_sel = Some(i);
                                self.focus = crate::app::Focus::Library;
                            }
                            if r.double_clicked() {
                                self.lib_rename = Some((i, it.name.clone()));
                            }
                            r.on_hover_text("Double-clic pour renommer");
                        }
                        ui.label(RichText::new(&it.category).small().color(ACCENT));
                        let kind = match it.kind {
                            LibKind::OneShot => "one-shot",
                            LibKind::Instrument => "instrument",
                        };
                        ui.label(RichText::new(format!("{kind} · {}", util::note_name(it.note as i32))).small().color(DIM));
                        if !it.tags.is_empty() {
                            ui.label(RichText::new(it.tags.join(" · ")).small().italics().color(DIM));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("🗑").on_hover_text("Supprimer").clicked() {
                                action = Some((i, "del", 0, 0));
                            }
                            if ui.small_button("🎹 Forge").on_hover_text("Ouvrir le preset dans Forge").clicked() {
                                action = Some((i, "forge", 0, 0));
                            }
                            if ui.small_button("➕ Piste").on_hover_text("Nouvelle piste avec ce son seul (instrument : synthé, one-shot : pad 1)").clicked() {
                                action = Some((i, "track", 0, 0));
                            }
                            ui.menu_button("🔊 Pad", |ui| pad_menu(ui, &kits, i, &mut action));
                        });
                    });
                });
                })
                .response;
                if card.hovered() {
                    self.set_hint("Clic : sélectionner · Double-clic sur le nom ou F2 : renommer · Clic droit : menu · Suppr : corbeille (Ctrl+Z pour restaurer)");
                }
                if card.clicked() || card.secondary_clicked() {
                    self.lib_sel = Some(i);
                    self.focus = crate::app::Focus::Library;
                }
                card.context_menu(|ui| {
                    ui.label(RichText::new(&it.name).strong());
                    if ui.button("▶ Écouter").clicked() {
                        action = Some((i, "play", 0, 0));
                        ui.close_menu();
                    }
                    if ui.button("🎹 Ouvrir dans Forge").clicked() {
                        action = Some((i, "forge", 0, 0));
                        ui.close_menu();
                    }
                    if ui.button("➕ Nouvelle piste (ce son seul)").clicked() {
                        action = Some((i, "track", 0, 0));
                        ui.close_menu();
                    }
                    if ui.button("🎵 Nouvelle piste sample mélodique").on_hover_text("Le son joué sur tout le clavier du piano roll").clicked() {
                        action = Some((i, "sampler", 0, 0));
                        ui.close_menu();
                    }
                    ui.menu_button("🔊 Sur un pad", |ui| pad_menu(ui, &kits, i, &mut action));
                    if ui.button(if it.fav { "♡ Retirer des favoris" } else { "♥ Ajouter aux favoris" }).clicked() {
                        action = Some((i, "fav", 0, 0));
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Renommer").shortcut_text("F2")).clicked() {
                        self.lib_rename = Some((i, it.name.clone()));
                        ui.close_menu();
                    }
                    if ui.add(egui::Button::new("🗑 Mettre à la corbeille").shortcut_text("Suppr")).clicked() {
                        action = Some((i, "del", 0, 0));
                        ui.close_menu();
                    }
                });
            }
        });
        let Some((i, a, ti, pad)) = action else { return };
        let it = self.lib[i].clone();
        match a {
            "play" => self.lib_preview(i),
            "fav" => self.lib_toggle_fav(i),
            "rename" => {
                if let Some((_, s)) = self.lib_rename.take() {
                    let s = s.trim().to_string();
                    if !s.is_empty() && s != it.name {
                        let mut ni = it.clone();
                        ni.name = s;
                        match library::write_meta(&ni) {
                            Ok(()) => self.lib[i] = ni,
                            Err(e) => self.toast(e),
                        }
                    }
                }
            }
            "del" => self.lib_delete(i),
            "forge" => self.lib_open_forge(i),
            "track" => {
                self.lib_new_track(i);
                self.tab = Tab::Grid;
            }
            "pad" => self.lib_to_pad(i, ti, pad),
            "sampler" => {
                self.lib_new_sampler(i);
                self.tab = Tab::Grid;
            }
            _ => {}
        }
    }
}

fn pad_menu(ui: &mut Ui, kits: &[(usize, String)], i: usize, action: &mut Option<(usize, &'static str, usize, usize)>) {
    if kits.is_empty() {
        ui.label("Aucune piste kit");
    }
    for (ti, n) in kits {
        ui.menu_button(n, |ui| {
            for p in 0..PADS {
                if ui.button(format!("Pad {}", p + 1)).clicked() {
                    *action = Some((i, "pad", *ti, p));
                    ui.close_menu();
                }
            }
        });
    }
}
