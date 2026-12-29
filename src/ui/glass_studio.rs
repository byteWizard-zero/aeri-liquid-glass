//! Liquid Glass Studio: live optical shader controls, curated presets, shareable `.json`
//! export/import, audio-reactive dock/cover glass visualizers, and the shared-element
//! flying hero cover transition between the bottom dock and Now Playing.

use egui::{Color32, Rect, Sense, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::{App, theme, widgets};
use crate::shader::{self, LiquidParams};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GlassPreset {
    pub name: String,
    pub ior: f32,
    pub thickness: f32,
    pub dispersion: f32,
    pub vibrancy: f32,
    pub specular: f32,
    pub glint: f32,
    pub bevel_width: f32,
    pub bevel_curve: f32,
    pub bevel_slope: f32,
}

impl GlassPreset {
    pub fn from_params(name: impl Into<String>, p: LiquidParams) -> Self {
        Self {
            name: name.into(),
            ior: p.ior,
            thickness: p.thickness,
            dispersion: p.dispersion,
            vibrancy: p.vibrancy,
            specular: p.specular,
            glint: p.glint,
            bevel_width: p.bevel_width,
            bevel_curve: p.bevel_curve,
            bevel_slope: p.bevel_slope,
        }
    }

    pub fn apply_to(&self, base: LiquidParams) -> LiquidParams {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        LiquidParams {
            ior: f(self.ior, 1.0, 1.85),
            thickness: f(self.thickness, 12.0, 90.0),
            dispersion: f(self.dispersion, 0.0, 0.18),
            vibrancy: f(self.vibrancy, 0.9, 2.2),
            specular: f(self.specular, 0.0, 2.2),
            glint: f(self.glint, 0.0, 1.0),
            bevel_width: f(self.bevel_width, 10.0, 64.0),
            bevel_curve: f(self.bevel_curve, 1.5, 5.0),
            bevel_slope: f(self.bevel_slope, 0.5, 4.5),
            ..base
        }
    }
}

pub fn built_in_presets() -> [GlassPreset; 4] {
    [
        GlassPreset {
            name: "Tahoe Crystal".into(),
            ior: 1.56,
            thickness: 52.0,
            dispersion: 0.085,
            vibrancy: 1.78,
            specular: 1.15,
            glint: 0.08,
            bevel_width: 34.0,
            bevel_curve: 4.0,
            bevel_slope: 2.8,
        },
        GlassPreset {
            name: "Minimal Frost".into(),
            ior: 1.24,
            thickness: 28.0,
            dispersion: 0.020,
            vibrancy: 1.32,
            specular: 0.65,
            glint: 0.04,
            bevel_width: 22.0,
            bevel_curve: 3.2,
            bevel_slope: 1.6,
        },
        GlassPreset {
            name: "Prism Neon".into(),
            ior: 1.72,
            thickness: 68.0,
            dispersion: 0.145,
            vibrancy: 2.05,
            specular: 1.55,
            glint: 0.25,
            bevel_width: 40.0,
            bevel_curve: 4.2,
            bevel_slope: 3.4,
        },
        GlassPreset {
            name: "Obsidian Pure".into(),
            ior: 1.64,
            thickness: 60.0,
            dispersion: 0.055,
            vibrancy: 1.90,
            specular: 1.35,
            glint: 0.14,
            bevel_width: 36.0,
            bevel_curve: 4.0,
            bevel_slope: 3.0,
        },
    ]
}

/// Loads persisted optical shader settings from `app.ron` into `shader::set_liquid_params`.
pub fn load(get: impl Fn(&str) -> Option<String>) {
    let mut p = shader::liquid_params();
    let num = |k: &str, lo: f32, hi: f32, cur: f32| {
        get(k).and_then(|s| s.parse::<f32>().ok()).filter(|v| v.is_finite()).map_or(cur, |v| v.clamp(lo, hi))
    };
    p.ior = num("glass_ior", 1.0, 1.85, p.ior);
    p.thickness = num("glass_thickness", 12.0, 90.0, p.thickness);
    p.dispersion = num("glass_dispersion", 0.0, 0.18, p.dispersion);
    p.vibrancy = num("glass_vibrancy", 0.9, 2.2, p.vibrancy);
    p.specular = num("glass_specular", 0.0, 2.2, p.specular);
    p.glint = num("glass_glint", 0.0, 1.0, p.glint);
    p.bevel_slope = num("glass_warp", 0.8, 4.5, p.bevel_slope);
    p.bevel_width = num("glass_bevel_width", 12.0, 64.0, p.bevel_width);
    p.bevel_curve = num("glass_bevel_curve", 1.5, 5.0, p.bevel_curve);
    shader::set_liquid_params(p);
    let color_glow = get("glass_color_glow").is_some_and(|v| v == "1");
    theme::set_glass_color_glow(color_glow, theme::glass_glow_color());
}

/// Saves current optical shader settings to `app.ron`.
pub fn save(storage: &mut dyn eframe::Storage) {
    let p = shader::liquid_params();
    storage.set_string("glass_ior", format!("{:.3}", p.ior));
    storage.set_string("glass_thickness", format!("{:.1}", p.thickness));
    storage.set_string("glass_dispersion", format!("{:.3}", p.dispersion));
    storage.set_string("glass_vibrancy", format!("{:.2}", p.vibrancy));
    storage.set_string("glass_specular", format!("{:.2}", p.specular));
    storage.set_string("glass_glint", format!("{:.2}", p.glint));
    storage.set_string("glass_warp", format!("{:.2}", p.bevel_slope));
    storage.set_string("glass_bevel_width", format!("{:.1}", p.bevel_width));
    storage.set_string("glass_bevel_curve", format!("{:.2}", p.bevel_curve));
}

/// Renders the **Liquid Glass Studio** section inside Settings › Appearance.
pub(super) fn section(app: &mut App, ui: &mut Ui) {
    super::pages::settings_section(
        ui,
        "Liquid Glass Studio",
        Some("Live optical refraction, prism dispersion, and shareable presets"),
        None,
        |ui| {
            let mut p = shader::liquid_params();
            let before = p;

            // Live optical preview strip: vibrant aurora gradient behind a real glass lens pill.
            paint_preview_strip(ui, app.accent_color());
            ui.add_space(6.0);

            // Curated one-click presets.
            ui.horizontal_wrapped(|ui| {
                for preset in built_in_presets() {
                    let active = (p.ior - preset.ior).abs() < 0.02
                        && (p.dispersion - preset.dispersion).abs() < 0.008
                        && (p.vibrancy - preset.vibrancy).abs() < 0.04;
                    if widgets::pill(ui, &preset.name, None, active).clicked() {
                        p = preset.apply_to(p);
                    }
                }
            });
            ui.add_space(4.0);

            // Glass atmosphere toggle: Clean Glass (no dark shadows) vs Dynamic Colored Glow.
            super::pages::setting_row(
                ui,
                "Glass atmosphere",
                Some("Clean crystal edges with no dark halos, or dynamic album-art colored glow blur"),
                |ui| {
                    let glow = theme::glass_color_glow();
                    ui.horizontal(|ui| {
                        if widgets::pill(ui, "Clean Glass", None, !glow).clicked() {
                            theme::set_glass_color_glow(false, app.accent_color());
                            ui.ctx().request_repaint();
                        }
                        if widgets::pill(ui, "Colored Glow", None, glow).clicked() {
                            theme::set_glass_color_glow(true, app.accent_color());
                            ui.ctx().request_repaint();
                        }
                    });
                },
            );
            super::pages::divider(ui);

            let slider_w = 210.0;
            super::pages::setting_row_wide(ui, "Edge warp", Some("Curved-lens distortion strength along glass rims"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.bevel_slope, (0.8, 4.5, 0.05), Some(0.8), Some(2.8), slider_w, "Edge warp");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Lens curve width", Some("Width of the curved glass meniscus rim (px)"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.bevel_width, (12.0, 64.0, 1.0), Some(12.0), Some(34.0), slider_w, "Lens width");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Meniscus bend", Some("How sharply the edge curve rolls into the clear center"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.bevel_curve, (1.5, 5.0, 0.05), Some(1.5), Some(4.0), slider_w, "Meniscus bend");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Refraction (IOR)", Some("How strongly curved edges bend pixels behind glass"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.ior, (1.0, 1.85, 0.01), Some(1.0), Some(1.56), slider_w, "Refraction");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Glass thickness", Some("Physical meniscus depth for edge lensing"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.thickness, (12.0, 90.0, 1.0), Some(12.0), Some(52.0), slider_w, "Thickness");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Prism dispersion", Some("RGB rainbow splitting along curved glass rims"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.dispersion, (0.0, 0.18, 0.005), Some(0.0), Some(0.085), slider_w, "Dispersion");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Vibrancy", Some("Color saturation boosted through the glass"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.vibrancy, (0.9, 2.2, 0.02), Some(0.9), Some(1.78), slider_w, "Vibrancy");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Specular rim", Some("Crisp edge light catch and bevel shine"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.specular, (0.0, 2.2, 0.05), Some(0.0), Some(1.15), slider_w, "Specular");
            });
            super::pages::divider(ui);
            super::pages::setting_row_wide(ui, "Pointer glint", Some("Subtle highlight angle shift following the cursor"), slider_w, |ui| {
                super::pages::slider_track_home(ui, &mut p.glint, (0.0, 1.0, 0.02), Some(0.0), Some(0.08), slider_w, "Glint");
            });
            super::pages::divider(ui);

            if p != before {
                shader::set_liquid_params(p);
                ui.ctx().request_repaint();
            }

            // Export / Import shareable preset JSON + Reset.
            ui.horizontal_wrapped(|ui| {
                if widgets::pill(ui, "Export preset .json", None, false).clicked() {
                    export_preset(app, shader::liquid_params());
                }
                if widgets::pill(ui, "Import preset .json", None, false).clicked() {
                    import_preset(app);
                }
                if widgets::pill(ui, "Reset defaults", None, false).clicked() {
                    shader::set_liquid_params(LiquidParams::default());
                    ui.ctx().request_repaint();
                }
            });
        },
    );
}

fn paint_preview_strip(ui: &mut Ui, accent: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    let r = theme::corner(16.0);
    let painter = ui.painter();
    let is_dark = !theme::light();

    // Vivid diagonal aurora backdrop underneath the preview lens so refraction jumps out.
    let mut mesh = egui::Mesh::default();
    let c0 = if is_dark { Color32::from_rgb(20, 26, 62) } else { Color32::from_rgb(138, 178, 255) };
    let c1 = accent;
    let c2 = if is_dark { Color32::from_rgb(16, 118, 138) } else { Color32::from_rgb(122, 232, 212) };
    let c3 = if is_dark { Color32::from_rgb(112, 32, 138) } else { Color32::from_rgb(255, 168, 224) };
    painter.rect_filled(rect, r, c0);
    let inner = rect.shrink(2.0);
    mesh.colored_vertex(inner.left_top(), c0);
    mesh.colored_vertex(inner.right_top(), c1);
    mesh.colored_vertex(inner.right_bottom(), c2);
    mesh.colored_vertex(inner.left_bottom(), c3);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.with_clip_rect(rect).add(mesh);

    // High-contrast vertical stripes behind the lens to make optical bending unmistakable.
    let stripes = 9;
    let step = rect.width() / stripes as f32;
    for i in 0..stripes {
        if i % 2 == 0 {
            let x = rect.left() + i as f32 * step;
            painter.with_clip_rect(rect).rect_filled(Rect::from_min_size(pos2(x, rect.top() + 8.0), vec2(step * 0.35, rect.height() - 16.0)), 6.0, Color32::from_white_alpha(68));
        }
    }

    // Real GLSL 3.30 Liquid Glass preview lens floating centered over the stripes.
    let lens = Rect::from_center_size(rect.center(), vec2((rect.width() * 0.56).min(240.0), 40.0));
    let lr = lens.height() * 0.5;
    if shader::glass_ready() {
        shader::frost(painter, lens, shader::Frost { look: [1.5, 1.85, 1.06], radius: lr, opacity: 1.0, fade: 0.0 });
    }
    painter.rect_filled(lens, lr, theme::glass_surface_fill(if is_dark { 0.08 } else { 0.22 }));
    painter.rect_stroke(lens, lr, theme::glass_rim_stroke(is_dark, true), egui::StrokeKind::Inside);
    theme::liquid_sheen_rect(painter, lens, lr, is_dark, 0.45);
    painter.text(lens.center(), egui::Align2::CENTER_CENTER, "Live Glass Preview", theme::semibold(12.5), Color32::WHITE);
}

fn export_preset(app: &mut App, params: LiquidParams) {
    let preset = GlassPreset::from_params("Custom Liquid Glass", params);
    let Ok(json) = serde_json::to_string_pretty(&preset) else {
        app.toast("Could not serialize preset");
        return;
    };
    let path = super::picking(|| {
        rfd::FileDialog::new()
            .set_title("Export Liquid Glass Preset")
            .add_filter("JSON Preset", &["json"])
            .set_file_name("Aeri Liquid Glass Preset.json")
            .save_file()
    });
    let Some(path) = path else { return };
    match std::fs::write(&path, json) {
        Ok(()) => app.toast(format!("Exported {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "preset.json".into()))),
        Err(e) => app.toast(format!("Export failed: {e}")),
    }
}

fn import_preset(app: &mut App) {
    let path = super::picking(|| {
        rfd::FileDialog::new()
            .set_title("Import Liquid Glass Preset")
            .add_filter("JSON Preset", &["json"])
            .pick_file()
    });
    let Some(path) = path else { return };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        app.toast("Could not read preset file");
        return;
    };
    match serde_json::from_str::<GlassPreset>(&raw) {
        Ok(preset) => {
            shader::set_liquid_params(preset.apply_to(shader::liquid_params()));
            app.toast(format!("Applied preset: {}", preset.name));
        }
        Err(e) => app.toast(format!("Invalid preset JSON: {e}")),
    }
}

// ------------------------------------------------------------------ audio-reactive glass visualizers

/// Draws a smooth, luminous, audio-reactive frequency wave woven along the top edge of
/// the floating Now Playing capsule dock. Costs 0% GPU/CPU when audio is paused.
pub(super) fn paint_dock_glass_ribbon(painter: &egui::Painter, bar: Rect, radius: f32, bars: &[f32], accent: Color32, is_dark: bool) {
    if bars.is_empty() {
        return;
    }
    let inset = (radius * 0.62).min(bar.width() * 0.16);
    let left = bar.left() + inset;
    let right = bar.right() - inset;
    let width = (right - left).max(1.0);
    let n = bars.len();
    let base_y = bar.top() + 1.0;

    let mut pts = Vec::with_capacity(n + 2);
    pts.push(pos2(left, base_y));
    for (i, &v) in bars.iter().enumerate() {
        let t = if n > 1 { i as f32 / (n - 1) as f32 } else { 0.5 };
        // Smoothly taper the ribbon near the capsule corners.
        let env = (t * std::f32::consts::PI).sin().powf(0.65);
        let h = (v.clamp(0.0, 1.0) * 14.0 * env).min(14.0);
        pts.push(pos2(left + t * width, base_y - h));
    }
    pts.push(pos2(right, base_y));

    let energy: f32 = (bars.iter().take(6).sum::<f32>() / 6.0_f32.min(n as f32)).clamp(0.0, 1.0);
    let glow_a = if is_dark { 0.18 + 0.34 * energy } else { 0.14 + 0.24 * energy };
    let line_a = if is_dark { 0.42 + 0.48 * energy } else { 0.34 + 0.38 * energy };

    // Soft glowing ribbon aura upward from the dock rim.
    for i in 0..pts.len().saturating_sub(1) {
        let p0 = pts[i];
        let p1 = pts[i + 1];
        let mid_h = ((base_y - p0.y) + (base_y - p1.y)) * 0.5;
        if mid_h > 0.3 {
            let strip = Rect::from_min_max(pos2(p0.x, base_y - mid_h), pos2(p1.x.max(p0.x + 1.0), base_y + 1.0));
            painter.rect_filled(strip, 2.0, theme::with_alpha(accent, glow_a * (mid_h / 14.0).clamp(0.2, 1.0)));
        }
    }
    // Crisp luminous top edge tracing the live audio spectrum.
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.5, theme::with_alpha(accent, line_a))));
    // White specular crest over strong bass hits.
    if energy > 0.25 {
        painter.hline(left..=right, base_y, egui::Stroke::new(1.0, Color32::from_white_alpha(((energy - 0.25) * 180.0).clamp(0.0, 120.0) as u8)));
    }
}

/// Draws a soft, breathing audio-reactive halo ring behind the Now Playing hero artwork.
pub(super) fn paint_hero_cover_halo(painter: &egui::Painter, art: Rect, radius: f32, round: bool, bars: &[f32], accent: Color32) {
    if bars.is_empty() {
        return;
    }
    let bass: f32 = (bars.iter().take(4).sum::<f32>() / 4.0_f32.min(bars.len() as f32)).clamp(0.0, 1.0);
    if bass < 0.04 {
        return;
    }
    let spread = 4.0 + bass * 22.0;
    let alpha = 0.08 + bass * 0.26;
    if round {
        painter.circle_stroke(art.center(), art.width() * 0.5 + spread * 0.5, egui::Stroke::new(spread * 0.45, theme::with_alpha(accent, alpha * 0.55)));
        painter.circle_stroke(art.center(), art.width() * 0.5 + 1.5, egui::Stroke::new(1.8, theme::with_alpha(Color32::WHITE, alpha * 0.8)));
    } else {
        let glow_rect = art.expand(spread * 0.45);
        painter.rect_stroke(glow_rect, radius + spread * 0.35, egui::Stroke::new(spread * 0.4, theme::with_alpha(accent, alpha * 0.45)), egui::StrokeKind::Outside);
        painter.rect_stroke(art.expand(1.0), radius + 1.0, egui::Stroke::new(1.5, theme::with_alpha(Color32::WHITE, alpha * 0.65)), egui::StrokeKind::Outside);
    }
}

// ------------------------------------------------------------------ shared-element flying hero cover

fn dock_cover_id() -> egui::Id {
    egui::Id::unique("spatial-dock-cover-rect")
}

fn hero_cover_id() -> egui::Id {
    egui::Id::unique("spatial-hero-cover-rect")
}

pub(super) fn record_dock_cover(ctx: &egui::Context, rect: Rect, radius: f32) {
    ctx.data_mut(|d| d.insert_temp(dock_cover_id(), (rect, radius)));
}

pub(super) fn record_hero_cover(ctx: &egui::Context, rect: Rect, radius: f32) {
    ctx.data_mut(|d| d.insert_temp(hero_cover_id(), (rect, radius)));
}

/// Interpolates a crisp rounded album cover flying between the bottom dock thumbnail and the
/// Now Playing hero cover during open/close spring transitions.
pub(super) fn paint_flying_cover(app: &App, ctx: &egui::Context, progress: f32) {
    let t = progress.clamp(0.0, 1.0);
    if !(0.02..=0.98).contains(&t) {
        return;
    }
    let Some(track) = app.current() else { return };
    let (Some((dock_rect, dock_r)), Some((hero_rect, hero_r))) = (
        ctx.data(|d| d.get_temp::<(Rect, f32)>(dock_cover_id())),
        ctx.data(|d| d.get_temp::<(Rect, f32)>(hero_cover_id())),
    ) else {
        return;
    };
    let lerp_f = |a: f32, b: f32| a + (b - a) * t;
    let r = Rect::from_min_max(
        pos2(lerp_f(dock_rect.left(), hero_rect.left()), lerp_f(dock_rect.top(), hero_rect.top())),
        pos2(lerp_f(dock_rect.right(), hero_rect.right()), lerp_f(dock_rect.bottom(), hero_rect.bottom())),
    );
    let rad = lerp_f(dock_r, hero_r);
    // Fade smoothly out right at the endpoints so it hands off invisibly to the real covers.
    let edge_alpha = (t / 0.14).min((1.0 - t) / 0.14).clamp(0.0, 1.0);
    let area = egui::Area::new(egui::Id::unique("spatial-flying-cover"))
        .order(egui::Order::Foreground)
        .fixed_pos(r.min)
        .interactable(false)
        .constrain(false);
    area.show(ctx, |ui| {
        ui.set_opacity(edge_alpha);
        let px = (r.width().max(r.height()) * ctx.pixels_per_point()).ceil() as u32;
        widgets::paint_song_cover_shown(ui, r, track, rad, px);
        ui.painter().rect_stroke(r, rad, egui::Stroke::new(0.8, Color32::from_white_alpha(64)), egui::StrokeKind::Inside);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_apply_clamps_invalid_values() {
        let bad = GlassPreset {
            name: "Bad".into(),
            ior: 9.9,
            thickness: -5.0,
            dispersion: f32::NAN,
            vibrancy: 5.0,
            specular: -2.0,
            glint: 4.0,
            bevel_width: 200.0,
            bevel_curve: 0.1,
            bevel_slope: 99.0,
        };
        let p = bad.apply_to(LiquidParams::default());
        assert_eq!(p.ior, 1.85);
        assert_eq!(p.thickness, 12.0);
        assert_eq!(p.dispersion, 0.0);
        assert_eq!(p.vibrancy, 2.2);
        assert_eq!(p.specular, 0.0);
        assert_eq!(p.glint, 1.0);
    }

    #[test]
    fn built_in_presets_round_trip_json() {
        for preset in built_in_presets() {
            let json = serde_json::to_string(&preset).unwrap();
            let parsed: GlassPreset = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, preset);
        }
    }
}
