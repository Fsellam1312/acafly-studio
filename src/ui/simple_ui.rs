//! Forge en mode Simple : type de son, son de départ, 6 réglages-concepts, enveloppes.
//! La logique est dans src/simple.rs ; ici seulement l'affichage.

use crate::app::App;
use crate::dsp::patch::{self, Patch};
use crate::params::{pid, Curve, ParamDef, PARAMS};
use crate::simple::{self, Kind, Simple, ENV_FIELDS, N, NAMES};
use crate::ui::widgets::{self, ACCENT, DIM, MODC, TEXT};
use egui::{pos2, vec2, Color32, RichText, Sense, Stroke, Ui};

const ENV_LABELS: [&str; 4] = ["Attaque", "Déclin", "Maintien", "Relâchement"];
const ENV_WHY: [&str; 4] = [
    "Temps de montée au début de la note. Court = ça claque ; long = le son arrive en douceur.",
    "Temps de descente après la montée, jusqu'au niveau de maintien.",
    "Niveau tenu tant que la note est appuyée. 0 = le son retombe à rien même si on tient la note (batterie, pluck).",
    "Temps d'extinction après avoir relâché la note.",
];

fn concept_def() -> ParamDef {
    ParamDef { id: String::new(), label: "", min: -1.0, max: 1.0, def: 0.0, curve: Curve::Lin, options: &[], unit: "" }
}

impl App {
    /// État Simple valable pour le patch en cours (recentré si le son a changé ailleurs).
    fn simple_state(&mut self) -> &mut Simple {
        if !self.simple.as_ref().map(|s| s.valid_for(&self.patch)).unwrap_or(false) {
            self.simple = Some(Simple::new(&self.patch));
        }
        self.simple.as_mut().unwrap()
    }

    pub fn simple_ui(&mut self, ui: &mut Ui) {
        let kind = Kind::from_category(&self.patch.category);
        let fresh = self.simple.as_ref().map(|s| s.valid_for(&self.patch)).unwrap_or(false);

        // --- type de son + son de départ ---
        ui.horizontal(|ui| {
            ui.label(RichText::new("Type de son").color(DIM));
            let mut k = kind;
            egui::ComboBox::from_id_salt("simple_kind").width(150.0).selected_text(k.label()).show_ui(ui, |ui| {
                for c in Kind::ALL {
                    ui.selectable_value(&mut k, c, c.label());
                }
            });
            if k != kind {
                self.patch.category = k.categories()[0].to_string();
            }
            ui.menu_button("Partir d'un son ⏷", |ui| {
                ui.set_min_width(240.0);
                let cats = k.categories();
                let items: Vec<(String, std::path::PathBuf)> = self.lib.iter().filter(|it| cats.contains(&it.category.as_str())).map(|it| (it.name.clone(), it.preset())).collect();
                ui.label(RichText::new("Bibliothèque").small().color(DIM));
                if items.is_empty() {
                    ui.label(RichText::new("aucun son de ce type").small().color(DIM));
                }
                egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                    for (name, path) in items {
                        if ui.button(&name).clicked() {
                            match Patch::load(&path) {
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
                    let usine: Vec<Patch> = patch::factory_presets().into_iter().filter(|p| cats.contains(&p.category.as_str())).collect();
                    if !usine.is_empty() {
                        ui.separator();
                        ui.label(RichText::new("Usine").small().color(DIM));
                        for p in usine {
                            if ui.button(&p.name).clicked() {
                                self.load_patch(p);
                                ui.close_menu();
                            }
                        }
                    }
                });
            });
            if !fresh && self.simple.is_some() {
                ui.label(RichText::new("son modifié : les réglages repartent du son actuel").small().color(MODC));
            }
        });
        ui.add_space(6.0);

        // --- 6 réglages ---
        widgets::section(ui, "RÉGLAGES", |ui| {
            ui.horizontal(|ui| {
                let def = concept_def();
                for i in 0..N {
                    if !simple::available(i, kind) {
                        continue;
                    }
                    ui.vertical(|ui| {
                        ui.set_width(70.0);
                        let cur = if fresh { self.simple.as_ref().unwrap().knobs[i] } else { 0.5 };
                        let mut v = cur * 2.0 - 1.0;
                        let r = widgets::knob(ui, &def, &mut v, 0.0, Some(NAMES[i])).on_hover_text(simple::why(i, kind));
                        if r.changed() {
                            let cur_patch = self.patch.clone();
                            let np = self.simple_state().set_knob(i, (v + 1.0) / 2.0, kind, &cur_patch);
                            self.patch = np;
                        }
                    });
                }
            });
            ui.label(RichText::new("Centre = le son de départ. Double-clic sur un bouton pour y revenir. Survol = ce que fait le bouton et pourquoi.").small().color(DIM));
        });
        ui.add_space(4.0);

        // --- enveloppes ---
        ui.horizontal_top(|ui| {
            self.simple_env(ui, 0, "ENVELOPPE DU VOLUME", kind);
            if let Some((e, what)) = simple::second_env(&self.patch) {
                let title = format!("ENVELOPPE DE {}", what.to_uppercase());
                self.simple_env(ui, e, &title, kind);
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new("Les boutons écrivent de vrais réglages de Forge : passe en Expert pour les voir. Le son enregistré devient le nouveau centre.")
                .small()
                .color(DIM),
        );
    }

    fn simple_env(&mut self, ui: &mut Ui, env: usize, title: &str, kind: Kind) {
        widgets::section(ui, title, |ui| {
            let ids: Vec<usize> = ENV_FIELDS.iter().map(|f| pid(&format!("env{}.{f}", env + 1))).collect();
            let vals: Vec<f32> = ids.iter().map(|i| self.patch.p[*i]).collect();
            env_curve(ui, vals[0], vals[1], vals[2], vals[3]);
            ui.horizontal(|ui| {
                for (j, idx) in ids.iter().enumerate() {
                    let mut v = self.patch.p[*idx];
                    let r = widgets::knob(ui, &PARAMS[*idx], &mut v, 0.0, Some(ENV_LABELS[j])).on_hover_text(ENV_WHY[j]);
                    if r.changed() {
                        let cur = self.patch.clone();
                        let np = self.simple_state().set_env(env, j, v, kind, &cur);
                        self.patch = np;
                    }
                }
            });
        });
    }
}

/// Dessin de l'enveloppe (temps en échelle compressée pour que les temps courts restent visibles).
fn env_curve(ui: &mut Ui, a: f32, d: f32, s: f32, r: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(230.0, 60.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 4.0, Color32::from_rgb(24, 27, 34));
    let w = |t: f32| (1.0 + t * 20.0).ln();
    let hold = w(0.25);
    let total = (w(a) + w(d) + hold + w(r)).max(1e-3);
    let sx = (rect.width() - 8.0) / total;
    let x0 = rect.left() + 4.0;
    let y = |lv: f32| rect.bottom() - 4.0 - lv * (rect.height() - 8.0);
    let xa = x0 + w(a) * sx;
    let xd = xa + w(d) * sx;
    let xs = xd + hold * sx;
    let xr = xs + w(r) * sx;
    let pts = vec![pos2(x0, y(0.0)), pos2(xa, y(1.0)), pos2(xd, y(s)), pos2(xs, y(s)), pos2(xr, y(0.0))];
    p.add(egui::Shape::line(pts, Stroke::new(2.0_f32, ACCENT)));
    p.text(pos2(xs - 2.0, rect.top() + 2.0), egui::Align2::RIGHT_TOP, "note tenue", egui::FontId::proportional(10.0), TEXT.gamma_multiply(0.4));
}
