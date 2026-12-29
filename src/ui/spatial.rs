//! **6-Stem 3D Spatial Studio** UI (`v10.5.0`).
//!
//! Renders a floating Liquid Glass studio dialog with:
//! - Master on/off toggle + live engine badge (`Live 6-Stem 3D · 1.9× RT`)
//! - On-demand `htdemucs_6s_fp16weights.onnx` (130 MB) downloader with SHA-256 progress bar
//! - Draggable **3D Soundstage Orbit Pad** (6 color-coded stem orbs around listener head)
//! - 5 instant 3D presets (*Studio Stage*, *Concert Hall*, *8D Orbit*, *Instrumental 3D*, *Stereo Flat*)
//! - 8D Orbit speed slider (`0–90 °/s`)
//! - Per-stem **Gain (`0–200%`)**, **Mute (`M`)**, and **Solo (`S`)** controls

use egui::epaint::CornerRadius;
use egui::{Align2, Color32, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};

use super::{App, widgets};
use crate::spatial::{self, EngineState, NUM_STEMS, Preset, STEM_COLORS, STEM_NAMES};
use crate::theme::{self, icon};

fn stem_color(i: usize) -> Color32 {
    let [r, g, b] = STEM_COLORS[i % NUM_STEMS];
    Color32::from_rgb(r, g, b)
}

/// Renders the floating **6-Stem 3D Spatial Studio** dialog when `app.spatial_open` is true.
pub(super) fn studio_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.spatial_open {
        return;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.spatial_open = false;
        return;
    }

    let area_id = egui::Id::unique("spatial-studio-dlg");
    let mut close = false;
    let is_on = spatial::on();
    let st = spatial::state();
    let ready = spatial::ready();
    let (dl_busy, dl_done, dl_total, dl_err) = spatial::download_status();

    if dl_busy || (is_on && matches!(st, EngineState::Loading | EngineState::Buffering)) {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }

    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, -8.0))
        .show(ctx, |ui| {
            // Paint Liquid Glass refraction strictly *before* the dialog frame so UI stays razor-sharp.
            if crate::shader::glass_ready()
                && let Some(last) = ctx.memory(|m| m.area_rect(area_id))
            {
                crate::shader::frost(
                    ui.painter(),
                    last,
                    crate::shader::Frost { look: [5.5, 1.72, 1.05], radius: 26.0, opacity: 1.0, fade: 0.0 },
                );
            }
            let is_dark = !theme::light();
            let fill = if is_dark {
                Color32::from_rgba_unmultiplied(14, 14, 24, 146)
            } else {
                Color32::from_rgba_unmultiplied(250, 250, 255, 204)
            };
            egui::Frame::new()
                .fill(fill)
                .corner_radius(CornerRadius::same(26))
                .stroke(theme::glass_rim_stroke(is_dark, false))
                .shadow(theme::glass_shadow(6, 30, 0.34))
                .inner_margin(egui::Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(580.0);

                    // Header row
                    ui.horizontal(|ui| {
                        let (ir, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
                        widgets::icon_at(ui, ir.center(), icon::SPARKLES, 18.0, app.accent_color());
                        ui.vertical(|ui| {
                            ui.label(RichText::new("6-Stem 3D Spatial Studio").font(theme::bold(17.5)).color(theme::text()));
                            ui.label(RichText::new("Real HTDemucs 6-stem AI separation · binaural HRTF objects").font(theme::regular(11.5)).color(theme::text_dim()));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::pill(ui, "", Some(icon::X), false).clicked() {
                                close = true;
                            }
                            if ready {
                                let label = if is_on { "Spatial ON" } else { "Enable 3D" };
                                if widgets::pill(ui, label, None, is_on).clicked() {
                                    spatial::set_on(!is_on);
                                    if !is_on {
                                        app.toast("6-Stem 3D Spatial enabled (CPU 4-thread · zero GPU load)");
                                    }
                                }
                            }
                        });
                    });

                    ui.add_space(6.0);
                    status_banner(ui, &StatusCtx { ready, st, dl_busy, dl_done, dl_total, dl_err: dl_err.as_deref(), accent: app.accent_color() });
                    ui.add_space(10.0);

                    // Preset pills
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                        for p in Preset::ALL {
                            if widgets::chip(ui, p.label(), p == Preset::Orbit8D && spatial::orbit_speed() > 0.1).clicked() {
                                spatial::apply_preset(p);
                            }
                        }
                    });
                    ui.add_space(10.0);

                    // Main 2-column studio: Left = 3D Orbit Pad, Right = 6-Stem Mixer
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;

                        ui.vertical(|ui| {
                            orbit_pad(ui, 232.0, app.accent_color());
                            ui.add_space(8.0);
                            let mut orbit = spatial::orbit_speed();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("8D Orbit").font(theme::semibold(11.5)).color(theme::text_dim()));
                                let resp = ui.add(egui::Slider::new(&mut orbit, 0.0..=60.0).show_value(false).custom_formatter(|v, _| format!("{v:.0}°/s")));
                                if resp.changed() {
                                    spatial::set_orbit_speed(orbit);
                                }
                                ui.label(RichText::new(if orbit < 0.5 { "Off".to_owned() } else { format!("{orbit:.0}°/s") }).font(theme::regular(11.0)).color(theme::text_dim()));
                            });
                        });

                        ui.vertical(|ui| {
                            ui.set_width(310.0);
                            let mut any_solo = false;
                            for i in 0..NUM_STEMS {
                                if spatial::CTL.stem(i).solo {
                                    any_solo = true;
                                }
                            }
                            for i in 0..NUM_STEMS {
                                stem_row(ui, i, any_solo);
                                if i + 1 < NUM_STEMS {
                                    ui.add_space(4.0);
                                }
                            }
                        });
                    });
                    ui.add_space(10.0);
                    cache_bar(ui, app.accent_color());
                });
        });

    if close {
        app.spatial_open = false;
    }
}

struct StatusCtx<'a> {
    ready: bool,
    st: EngineState,
    dl_busy: bool,
    dl_done: u64,
    dl_total: u64,
    dl_err: Option<&'a str>,
    accent: Color32,
}

fn status_banner(ui: &mut Ui, ctx: &StatusCtx<'_>) {
    let StatusCtx { ready, st, dl_busy, dl_done, dl_total, dl_err, accent } = *ctx;
    if !ready {
        let rt_ok = spatial::runtime_installed();
        ui.horizontal(|ui| {
            if !rt_ok {
                ui.label(RichText::new("Install ONNX Runtime in Settings › Sing first").font(theme::regular(12.0)).color(Color32::from_rgb(255, 198, 78)));
            } else if dl_busy {
                let frac = if dl_total > 0 { dl_done as f32 / dl_total as f32 } else { 0.0 };
                ui.add(egui::ProgressBar::new(frac).desired_width(260.0).text(format!("Downloading 6-stem model… {:.0}%", frac * 100.0)));
            } else {
                let msg = dl_err.unwrap_or("Requires htdemucs_6s_fp16weights.onnx (130 MB, SHA-256 verified)");
                ui.label(RichText::new(msg).font(theme::regular(12.0)).color(theme::text_dim()));
                if widgets::pill(ui, "Download 130 MB", Some(icon::DOWNLOAD), true).clicked() {
                    spatial::start_download();
                }
            }
        });
        return;
    }

    let (text, dot) = match st {
        EngineState::Off => ("Ready — enable 3D while a song plays to separate all 6 stems locally".to_owned(), theme::text_dim()),
        EngineState::Loading => ("Loading 6-stem HTDemucs engine on CPU (4 threads)…".to_owned(), Color32::from_rgb(255, 204, 80)),
        EngineState::Buffering => ("Separating first 7.8 s chunk (dry stereo playing meanwhile)…".to_owned(), Color32::from_rgb(90, 200, 250)),
        EngineState::Cached => (
            "Cached 6-Stem 3D · 0% CPU (instant seek & repeat)".to_owned(),
            Color32::from_rgb(82, 232, 168),
        ),
        EngineState::Live => {
            let rtf = spatial::rtf();
            let s = if rtf > 0.1 {
                format!("Live 6-Stem 3D Binaural · {rtf:.2}× realtime (0% GPU load)")
            } else {
                "Live 6-Stem 3D Binaural active".to_owned()
            };
            (s, Color32::from_rgb(76, 224, 179))
        }
        EngineState::OutOfStep => ("Seek alignment mismatch — playing dry stereo safely".to_owned(), Color32::from_rgb(255, 198, 78)),
        EngineState::Error => (
            format!("Engine error: {}", spatial::last_error().unwrap_or_else(|| "unknown".to_owned())),
            Color32::from_rgb(255, 106, 92),
        ),
    };
    ui.horizontal(|ui| {
        let (dr, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().circle_filled(dr.center(), 4.2, if matches!(st, EngineState::Live | EngineState::Cached) { dot } else { theme::lerp_color(dot, accent, 0.1) });
        ui.label(RichText::new(text).font(theme::semibold(11.5)).color(dot));
    });
}

fn cache_bar(ui: &mut Ui, accent: Color32) {
    let cache_id = egui::Id::unique("spatial-cache-stats-snap");
    let now = ui.input(|i| i.time);
    let ver = spatial::cache::version();
    let cached = ui.ctx().data(|d| d.get_temp::<(u64, f64, spatial::cache::CacheStats)>(cache_id));
    let mut cs = match cached {
        Some((v, t, s)) if v == ver && (now - t) < 1.0 => s,
        _ => {
            let fresh = spatial::cache::stats();
            ui.ctx().data_mut(|d| d.insert_temp(cache_id, (ver, now, fresh)));
            fresh
        }
    };
    let cur_limit = spatial::cache::limit_mb();
    let frac = if cs.limit_bytes > 0 { (cs.used_bytes as f32 / cs.limit_bytes as f32).clamp(0.0, 1.0) } else { 0.0 };

    ui.separator();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Cache: {} / {} · {} song{}",
                spatial::cache::fmt_bytes(cs.used_bytes),
                spatial::cache::fmt_bytes(cs.limit_bytes),
                cs.songs,
                if cs.songs == 1 { "" } else { "s" }
            ))
            .font(theme::semibold(11.5))
            .color(if frac > 0.90 { Color32::from_rgb(255, 198, 78) } else { theme::text_dim() }),
        );
        if cache_refresh_icon(ui).clicked() {
            spatial::cache::bump_version();
            cs = spatial::cache::stats();
            ui.ctx().data_mut(|d| d.insert_temp(cache_id, (spatial::cache::version(), now, cs)));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::chip(ui, "Clear", false).clicked() {
                spatial::cache::clear_all();
                let fresh = spatial::cache::stats();
                ui.ctx().data_mut(|d| d.insert_temp(cache_id, (spatial::cache::version(), now, fresh)));
            }
            for &mb in spatial::cache::LIMIT_PRESETS_MB.iter().rev() {
                let lbl = if mb >= 1024 { format!("{} GB", mb / 1024) } else { format!("{mb} MB") };
                if widgets::chip(ui, &lbl, cur_limit == mb).clicked() {
                    spatial::cache::set_limit_mb(mb);
                    let fresh = spatial::cache::stats();
                    ui.ctx().data_mut(|d| d.insert_temp(cache_id, (spatial::cache::version(), now, fresh)));
                }
            }
        });
    });
    let bar_h = 4.0;
    let (br, _) = ui.allocate_exact_size(vec2(ui.available_width(), bar_h), Sense::hover());
    ui.painter().rect_filled(br, 2.0, theme::glass(0.14));
    let fill_c = if frac > 0.90 { Color32::from_rgb(255, 160, 72) } else { accent };
    ui.painter().rect_filled(
        Rect::from_min_size(br.min, vec2(br.width() * frac, bar_h)),
        2.0,
        fill_c,
    );
}

/// Crisp vector refresh icon button matching Aeri's top navigation bar.
fn cache_refresh_icon(ui: &mut Ui) -> egui::Response {
    const D: f32 = 22.0;
    const SIZE: f32 = 13.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(D, D), Sense::click());
    let resp = resp.on_hover_text("Refresh spatial cache usage").on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.14);
    if h > 0.01 {
        ui.painter().circle_filled(rect.center(), D * 0.5, theme::glass(0.12 * h));
    }
    let col = theme::lerp_color(theme::text_dim(), theme::text(), h);
    let unit = SIZE * (if resp.is_pointer_button_down_on() { 0.88 } else { 1.0 }) / 24.0;
    let at = |x: f32, y: f32| rect.center() + vec2(x - 12.0, y - 12.0) * unit;
    let stroke = Stroke::new(2.1 * unit, col);
    let mut arc: Vec<egui::Pos2> = (0..=28)
        .map(|i| {
            let a = (i as f32 / 28.0) * 1.65 * std::f32::consts::PI - 0.5;
            at(12.0 + 8.5 * a.cos(), 12.0 + 8.5 * a.sin())
        })
        .collect();
    let tip = *arc.last().unwrap_or(&at(20.0, 9.0));
    ui.painter().add(egui::Shape::line(std::mem::take(&mut arc), stroke));
    ui.painter().add(egui::Shape::line(vec![tip + vec2(-3.5 * unit, -2.5 * unit), tip, tip + vec2(2.8 * unit, -3.2 * unit)], stroke));
    resp
}

/// Interactive circular **3D Soundstage Orbit Pad** — drag any of the 6 colored stem orbs around your head.
fn orbit_pad(ui: &mut Ui, side: f32, accent: Color32) {
    let (pad, pad_resp) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let center = pad.center();
    let max_r = side * 0.44;
    let p = ui.painter().with_clip_rect(pad);

    // Subtle glass dome floor + concentric distance rings.
    p.circle_filled(center, max_r + 8.0, theme::glass(if theme::light() { 0.12 } else { 0.08 }));
    for frac in [0.35_f32, 0.68, 1.0] {
        p.circle_stroke(center, max_r * frac, Stroke::new(0.85, theme::glass(0.18)));
    }
    p.line_segment([pos2(center.x - max_r, center.y), pos2(center.x + max_r, center.y)], Stroke::new(0.6, theme::glass(0.12)));
    p.line_segment([pos2(center.x, center.y - max_r), pos2(center.x, center.y + max_r)], Stroke::new(0.6, theme::glass(0.12)));

    // Compass markers.
    let lf = theme::semibold(9.5);
    p.text(pos2(center.x, center.y - max_r - 1.0), Align2::CENTER_BOTTOM, "FRONT", lf.clone(), theme::text_dim());
    p.text(pos2(center.x, center.y + max_r + 1.0), Align2::CENTER_TOP, "BACK", lf.clone(), theme::text_dim());
    p.text(pos2(center.x - max_r - 2.0, center.y), Align2::RIGHT_CENTER, "L", lf.clone(), theme::text_dim());
    p.text(pos2(center.x + max_r + 2.0, center.y), Align2::LEFT_CENTER, "R", lf, theme::text_dim());

    // Listener head icon at center.
    p.circle_filled(center, 11.0, theme::with_alpha(accent, 0.25));
    p.circle_stroke(center, 11.0, Stroke::new(1.2, theme::with_alpha(accent, 0.85)));
    p.circle_filled(pos2(center.x, center.y - 9.0), 2.5, Color32::WHITE);

    // 6 draggable stem orbs.
    for (i, stem_name) in STEM_NAMES.iter().enumerate() {
        let s = spatial::CTL.stem(i);
        let az_rad = s.azimuth.to_radians();
        let norm_d = ((s.distance - 0.25) / (1.6 - 0.25)).clamp(0.14, 1.0);
        let r = norm_d * max_r;
        let orb_pos = pos2(center.x + az_rad.sin() * r, center.y - az_rad.cos() * r);
        let hit = Rect::from_center_size(orb_pos, vec2(28.0, 28.0));
        let resp = ui.interact(hit, pad_resp.id.with(("orb", i)), Sense::drag());

        // Dragging updates lock-free atomic state directly (zero RwLock / zero deadlock).
        if resp.dragged()
            && let Some(ptr) = resp.interact_pointer_pos()
        {
            let dx = ptr.x - center.x;
            let dy = ptr.y - center.y;
            let dist_px = (dx * dx + dy * dy).sqrt().clamp(max_r * 0.14, max_r);
            let new_az = dx.atan2(-dy).to_degrees();
            let new_dist = 0.25 + (dist_px / max_r) * (1.6 - 0.25);
            spatial::CTL.set_pos(i, new_az, new_dist);
        }

        let col = stem_color(i);
        let hov = resp.hovered() || resp.dragged();
        let alpha = if s.mute { 0.30 } else { 0.92 };
        let rad = if hov { 13.5 } else { 11.0 };
        if hov {
            p.circle_filled(orb_pos, rad + 5.0, theme::with_alpha(col, 0.28));
        }
        p.circle_filled(orb_pos, rad, theme::with_alpha(col, alpha));
        p.circle_stroke(orb_pos, rad, Stroke::new(1.1, Color32::from_white_alpha(if hov { 235 } else { 170 })));
        let short = &stem_name[..1];
        p.text(orb_pos, Align2::CENTER_CENTER, short, theme::bold(10.0), theme::on_fill(col));

        let _ = resp
            .on_hover_cursor(egui::CursorIcon::Grab)
            .on_hover_text(format!("{stem_name}: {:.0}° · dist {:.2}", s.azimuth, s.distance));
    }
}

fn stem_row(ui: &mut Ui, i: usize, any_solo: bool) {
    let s = spatial::CTL.stem(i);
    let col = stem_color(i);
    let silenced = s.mute || (any_solo && !s.solo);
    let mut gain = s.gain * 100.0;

    ui.horizontal(|ui| {
        let (dr, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().circle_filled(dr.center(), 4.5, theme::with_alpha(col, if silenced { 0.28 } else { 1.0 }));
        ui.add_sized([54.0, 22.0], egui::Label::new(RichText::new(STEM_NAMES[i]).font(theme::semibold(12.5)).color(if silenced { theme::text_dim() } else { theme::text() })));

        let sl = ui.add_sized(
            [128.0, 20.0],
            egui::Slider::new(&mut gain, 0.0..=200.0).show_value(false),
        );
        if sl.changed() {
            spatial::CTL.set_gain(i, gain / 100.0);
        }
        ui.add_sized([38.0, 20.0], egui::Label::new(RichText::new(format!("{gain:.0}%")).font(theme::regular(11.0)).color(theme::text_dim())));

        if mini_toggle(ui, "M", s.mute, Color32::from_rgb(255, 106, 92)).clicked() {
            spatial::CTL.set_mute(i, !s.mute);
        }
        if mini_toggle(ui, "S", s.solo, col).clicked() {
            spatial::CTL.set_solo(i, !s.solo);
        }
    });
}

fn mini_toggle(ui: &mut Ui, label: &str, on: bool, accent: Color32) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(24.0, 22.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if on { theme::with_alpha(accent, 0.88) } else { theme::glass(if resp.hovered() { 0.14 } else { 0.08 }) };
    ui.painter().rect_filled(r, 7.0, fill);
    ui.painter().rect_stroke(r, 7.0, Stroke::new(0.8, if on { Color32::from_white_alpha(180) } else { theme::glass(0.18) }), egui::StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, label, theme::bold(10.5), if on { theme::on_fill(accent) } else { theme::text_dim() });
    resp
}

#[cfg(test)]
mod tests {
    #[test]
    fn frost_is_always_painted_before_frame_content() {
        let src = include_str!("spatial.rs");
        let start = src.find("pub(super) fn studio_dialog").expect("dialog exists");
        let rest = &src[start..];
        let frost_pos = rest.find("crate::shader::frost(").expect("frost exists");
        let frame_pos = rest.find("Frame::new()").expect("frame exists");
        assert!(frost_pos < frame_pos, "studio_dialog must paint shader::frost BEFORE Frame::new().show(...)");
    }
}
