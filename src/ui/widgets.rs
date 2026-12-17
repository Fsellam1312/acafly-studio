//! Widgets dessinés à la main : knob (avec anneau de modulation), VU-mètre, étiquettes.

use crate::params::ParamDef;
use egui::{pos2, vec2, Color32, CornerRadius, FontId, Pos2, Response, Sense, Stroke, StrokeKind, Ui};

pub const ACCENT: Color32 = Color32::from_rgb(90, 200, 255);
pub const MODC: Color32 = Color32::from_rgb(255, 170, 60);
pub const BG: Color32 = Color32::from_rgb(22, 24, 30);
pub const PANEL: Color32 = Color32::from_rgb(30, 33, 41);
pub const PANEL2: Color32 = Color32::from_rgb(38, 42, 52);
pub const DIM: Color32 = Color32::from_rgb(120, 128, 145);
pub const TEXT: Color32 = Color32::from_rgb(220, 225, 235);

const START: f32 = 0.75 * std::f32::consts::PI;
const SWEEP: f32 = 1.5 * std::f32::consts::PI;

fn arc(c: Pos2, r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = (((a1 - a0).abs() / 0.12).ceil() as usize).max(2);
    (0..=n).map(|i| { let a = a0 + (a1 - a0) * i as f32 / n as f32; c + vec2(a.cos(), a.sin()) * r }).collect()
}

/// Knob sur un paramètre. `mod_amt` : somme des modulations (en normalisé) pour l'anneau.
/// Renvoie la réponse ; `value` est modifiée en place.
pub fn knob(ui: &mut Ui, def: &ParamDef, value: &mut f32, mod_amt: f32, label: Option<&str>) -> Response {
    let size = vec2(46.0, 54.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let mut n = def.value_to_norm(*value);
    if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let d = -resp.drag_delta().y * if fine { 0.0008 } else { 0.006 };
        if d != 0.0 {
            n = (n + d).clamp(0.0, 1.0);
            let v = def.norm_to_value(n);
            if v != *value {
                *value = v;
                resp.mark_changed();
            }
        }
    }
    if resp.double_clicked() {
        *value = def.def;
        n = def.value_to_norm(*value);
        resp.mark_changed();
    }
    let p = ui.painter_at(rect.expand(2.0));
    let c = pos2(rect.center().x, rect.top() + 20.0);
    let r = 15.0;
    let hover_payload = resp.dnd_hover_payload::<crate::params::ModSrc>().is_some();
    if hover_payload {
        p.circle_filled(c, r + 6.0, MODC.gamma_multiply(0.25));
    }
    p.add(egui::Shape::line(arc(c, r, START, START + SWEEP), Stroke::new(4.0_f32, Color32::from_rgb(55, 60, 72))));
    let bip = def.min < 0.0 && def.max > 0.0;
    let a_zero = if bip { START + SWEEP * def.value_to_norm(0.0) } else { START };
    let a_val = START + SWEEP * n;
    if (a_val - a_zero).abs() > 0.01 {
        p.add(egui::Shape::line(arc(c, r, a_zero.min(a_val), a_zero.max(a_val)), Stroke::new(4.0_f32, ACCENT)));
    }
    if mod_amt.abs() > 0.001 {
        let m = (n + mod_amt).clamp(0.0, 1.0);
        let am = START + SWEEP * m;
        p.add(egui::Shape::line(arc(c, r + 5.0, a_val.min(am), a_val.max(am)), Stroke::new(2.5_f32, MODC)));
    }
    let tip = c + vec2(a_val.cos(), a_val.sin()) * (r - 7.0);
    p.line_segment([c, tip], Stroke::new(2.0_f32, TEXT));
    let text = label.unwrap_or(def.label);
    p.text(pos2(rect.center().x, rect.bottom() - 7.0), egui::Align2::CENTER_CENTER, text, FontId::proportional(10.5), DIM);
    if resp.hovered() || resp.dragged() {
        resp = resp.on_hover_text(format!("{} : {}\nGlisser · Maj = fin · double-clic = défaut", text, def.format(*value)));
    }
    resp
}

/// Combo sur un paramètre énuméré. Renvoie true si modifié.
pub fn enum_combo(ui: &mut Ui, id: impl std::hash::Hash, def: &ParamDef, value: &mut f32, width: f32) -> bool {
    let mut cur = *value as usize;
    let before = cur;
    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(def.options.get(cur).copied().unwrap_or("?"))
        .show_ui(ui, |ui| {
            for (i, o) in def.options.iter().enumerate() {
                ui.selectable_value(&mut cur, i, *o);
            }
        });
    if cur != before {
        *value = cur as f32;
        true
    } else {
        false
    }
}

/// Interrupteur On/Off compact.
pub fn toggle(ui: &mut Ui, on: &mut f32, text: &str) -> bool {
    let mut b = *on > 0.5;
    let r = ui.add(egui::Button::new(egui::RichText::new(text).strong().color(if b { BG } else { DIM })).fill(if b { ACCENT } else { PANEL2 }).min_size(vec2(22.0, 18.0)));
    if r.clicked() {
        b = !b;
        *on = if b { 1.0 } else { 0.0 };
        return true;
    }
    false
}

pub fn meter(ui: &mut Ui, level: f32, w: f32, h: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(2), Color32::from_rgb(15, 16, 20));
    let db = 20.0 * level.max(1e-6).log10();
    let x = ((db + 60.0) / 66.0).clamp(0.0, 1.0);
    let col = if level > 1.0 { Color32::from_rgb(255, 70, 70) } else if db > -6.0 { Color32::from_rgb(255, 200, 60) } else { Color32::from_rgb(90, 220, 120) };
    if w > h {
        p.rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * x, rect.height())), CornerRadius::same(2), col);
    } else {
        p.rect_filled(egui::Rect::from_min_max(pos2(rect.left(), rect.bottom() - rect.height() * x), rect.max), CornerRadius::same(2), col);
    }
}

pub fn section(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(PANEL).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        // le parent peut être horizontal : le contenu d'une section s'empile toujours verticalement
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(title).strong().color(ACCENT).size(12.0));
            add(ui);
        });
    });
}

pub fn stroke_rect(p: &egui::Painter, r: egui::Rect, col: Color32) {
    p.rect_stroke(r, CornerRadius::same(2), Stroke::new(1.0_f32, col), StrokeKind::Inside);
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(16, 17, 22);
    v.widgets.inactive.bg_fill = PANEL2;
    v.widgets.inactive.weak_bg_fill = PANEL2;
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(50, 56, 70);
    v.selection.bg_fill = Color32::from_rgb(40, 110, 150);
    v.override_text_color = Some(TEXT);
    ctx.set_visuals(v);
    let mut st = (*ctx.style()).clone();
    st.spacing.item_spacing = vec2(5.0, 4.0);
    st.spacing.button_padding = vec2(6.0, 2.0);
    st.text_styles.insert(egui::TextStyle::Body, FontId::proportional(13.0));
    st.text_styles.insert(egui::TextStyle::Button, FontId::proportional(13.0));
    st.text_styles.insert(egui::TextStyle::Small, FontId::proportional(10.5));
    ctx.set_style(st);
}

#[cfg(test)]
mod tests {
    /// Tous les symboles affichés par l'interface existent dans les polices d'egui (sinon : carré vide).
    #[test]
    fn glyphes_disponibles() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |_| {});
        let all = "—…↻−⏵⏷⏹⏺▶☰⚙⚠⚡✏✖➕⟲⟳⬆⬇·🎵🎹💾📁📂📚🔊🔍🔔🗑éèêàçôûî«»×≈◀🔁⏮⏭⏪⏩↺📈∞🔀♥♡";
        let missing: String = ctx.fonts(|f| all.chars().filter(|c| !f.has_glyph(&egui::FontId::proportional(13.0), *c)).collect());
        assert!(missing.is_empty(), "glyphes manquants : {missing}");
    }
}
