//! Now Playing's Sing chip and its card: first what Sing needs to download, then the
//! vocal's level. Sing itself is in `crate::sing`.

use std::sync::Mutex;
use std::time::Duration;

use egui::{Color32, Rect, Sense, Ui, pos2, vec2};

use super::{App, theme, widgets};
use crate::sing;

/// What the Sing card starts at, and its Reset.
pub const DEFAULT_LEVEL: u8 = 30;

/// The Sing chip, with its card under it (none where Sing can't run). Whether it has focus.
pub(super) fn chip(app: &mut App, ui: &mut Ui, compact: bool) -> bool {
    if !sing::supported() {
        return false;
    }
    let on = sing::on();
    let ok = sing::track_ok();
    let label = crate::tr!("sing");
    let resp = ui
        .scope(|ui| {
            if !ok {
                ui.disable();
                ui.multiply_opacity(0.45);
            }
            let r = if compact { super::titlebar::notch_chip(ui, label, on && ok) } else { widgets::default_chip(ui, label, on && ok) };
            r.on_disabled_hover_text(crate::tr!("sing-unavailable"))
        })
        .inner;
    let resp = if ok && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp)) { resp.on_hover_text(crate::tr!("sing-tip")) } else { resp };
    // Still getting the vocal ready: a dot on the chip, breathing.
    if on && ok && app.playing() && sing::preparing() {
        let t = ui.input(|i| i.time) as f32;
        let a = 0.35 + 0.45 * (0.5 + 0.5 * (t * std::f32::consts::TAU / 1.4).sin());
        let r = resp.rect;
        ui.painter().circle_filled(pos2(r.right() - 5.0, r.top() + 5.0), 3.0, theme::with_alpha(accent(ui), a));
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    let popup = widgets::menu_popup(&resp).align(egui::RectAlign::BOTTOM_END).align_alternatives(&[egui::RectAlign::TOP_END]);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
    if popup.close_behavior(card_close(ui.ctx())).show(|ui| card(app, ui)).is_none() {
        ui.ctx().data_mut(|d| d.remove::<bool>(dropdown_id()));
    }
    // The card open keeps the header's buttons out, as focus does.
    resp.has_focus() || open
}

fn accent(ui: &Ui) -> Color32 {
    ui.ctx().data(|d| d.get_temp::<Color32>(egui::Id::unique("accent"))).unwrap_or(theme::RED)
}

const PAD: f32 = 12.0;

/// A wrapped line of the card's text.
fn text(ui: &mut Ui, s: &str, size: f32, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(s).font(theme::regular(size)).color(color)).wrap());
}

fn card(app: &mut App, ui: &mut Ui) {
    widgets::menu_body(ui, 310.0);
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(PAD as i8, 8)).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        card_inner(app, ui);
    });
}

fn card_inner(app: &mut App, ui: &mut Ui) {
    // Back from downloading with the card open: Sing goes on, as Download was asked for.
    let installed = sing::install::installed();
    let want_on = egui::Id::unique("sing-on-when-installed");
    if installed && ui.ctx().data_mut(|d| d.remove_temp::<bool>(want_on)).unwrap_or(false) {
        sing::set_on(true);
    }
    if installed { controls(app, ui) } else { prompt(app, ui, want_on) }
}

/// Before the download: what it is, what it takes, and the button.
fn prompt(app: &mut App, ui: &mut Ui, want_on: egui::Id) {
    text(ui, crate::tr!("sing-intro"), 13.5, theme::text());
    // Which one to download (not while one is coming).
    ui.add_enabled_ui(!sing::install::running(), model_picker);
    // While it downloads, the whole of it (what's left shrinks as each file lands).
    let size = if sing::install::running() { sing::install::progress().1 } else { sing::install::download_size() };
    let size = crate::cache::size_text(size);
    text(ui, &crate::tr!("sing-download", size = size), 12.5, theme::text_dim());
    text(ui, crate::tr!("sing-local"), 12.5, theme::text_dim());
    text(ui, crate::tr!("sing-off-idle"), 12.5, theme::text_dim());
    ui.add_space(4.0);
    if sing::install::running() {
        let (done, total) = sing::install::progress();
        let f = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
        ui.painter().rect_filled(bar, 3.0, theme::glass(0.14));
        ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())), 3.0, accent(ui));
        let line = crate::tr!("sing-downloading", done = crate::cache::size_text(done), total = crate::cache::size_text(total));
        text(ui, &line, 12.5, theme::text_dim());
        ui.horizontal(|ui| {
            if widgets::pill(ui, crate::tr!("sing-cancel"), None, false).clicked() {
                sing::install::cancel();
                ui.ctx().data_mut(|d| d.remove_temp::<bool>(want_on));
            }
        });
        ui.ctx().request_repaint_after(Duration::from_millis(100));
        return;
    }
    if let Some(e) = sing::install::error() {
        text(ui, &crate::tr!("sing-install-failed", error = e), 12.5, theme::RED);
    } else if sing::install::damaged() {
        text(ui, crate::tr!("sing-damaged"), 12.5, theme::RED);
    }
    ui.horizontal(|ui| {
        if widgets::pill(ui, crate::tr!("sing-install"), None, true).clicked() && sing::install::begin() {
            ui.ctx().data_mut(|d| d.insert_temp(want_on, true));
            let http = app.backend.http();
            app.backend.spawn(async move { sing::install::run(http).await });
        }
    });
}

/// Installed: on and off, dual-stem mixer, pitch/key shift, Karaoke Studio, and WAV export.
fn controls(app: &mut App, ui: &mut Ui) {
    let on = sing::on();
    if on {
        let green = Color32::from_rgb(48, 209, 88);
        let playing = app.playing();
        let status = if let Some(e) = sing::failed() {
            Some((crate::tr!("sing-failed", error = e), theme::RED))
        } else if !sing::track_ok() {
            Some((crate::tr!("sing-unavailable").to_owned(), theme::text_dim()))
        } else if app.sing_level >= 100 && app.sing_inst_level == 100 {
            Some(("Full vocals — drag Vocals left to 0% to mute".to_owned(), theme::text_dim()))
        } else if sing::out_of_step() {
            Some((crate::tr!("sing-out-of-step").to_owned(), theme::text_dim()))
        } else if !playing {
            Some(("Paused — press Play to start Sing".to_owned(), theme::text_dim()))
        } else if sing::preparing() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
            Some((crate::tr!("sing-preparing").to_owned(), theme::text_dim()))
        } else if app.sing_level == 0 {
            Some(("Active • Instrumental only (vocals muted)".to_owned(), green))
        } else {
            Some((format!("Active • Keeping {}% vocals", app.sing_level), green))
        };
        if let Some((s, color)) = status {
            text(ui, &s, 12.0, color);
        }

        // Vocals slider (0% = muted/instrumental, 100% = full vocals kept).
        let name = crate::tr!("sing-vocals");
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(name).font(theme::semibold(13.0)).color(theme::text()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{}%", app.sing_level)).font(theme::regular(12.5)).color(theme::text_dim()));
            });
        });
        let mut v = app.sing_level as f32;
        let w = ui.available_width();
        super::pages::slider_track_home(ui, &mut v, (0.0, 100.0, 5.0), Some(0.0), Some(DEFAULT_LEVEL as f32), w, name);
        app.sing_level = v.round().clamp(0.0, 100.0) as u8;
        sing::set_level(app.sing_level as f32 / 100.0);
        text(ui, "0% = instrumental  •  100% = full vocals", 11.5, theme::text_dim());

        // Instrumental gain slider (0-200%, 100% = natural).
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Instrumental").font(theme::semibold(13.0)).color(theme::text()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(format!("{}%", app.sing_inst_level)).font(theme::regular(12.5)).color(theme::text_dim()));
            });
        });
        let mut iv = app.sing_inst_level as f32;
        super::pages::slider_track_home(ui, &mut iv, (0.0, 200.0, 5.0), Some(0.0), Some(100.0), w, "Instrumental");
        app.sing_inst_level = iv.round().clamp(0.0, 200.0) as u16;
        sing::set_inst_level(app.sing_inst_level as f32 / 100.0);

        // Quick key / pitch transpose (-6..+6 semitones, tempo preserved).
        key_transpose_row(app, ui);

        model_picker(ui);
        if app.jam.active() {
            text(ui, crate::tr!("sing-jam"), 12.5, theme::text_dim());
        }

        // Quick actions row: Mute vocals (0%), Karaoke Studio, Export WAV.
        ui.horizontal_wrapped(|ui| {
            let mute_lbl = if app.sing_level == 0 { "Unmute (100%)" } else { "Mute (0%)" };
            if widgets::pill(ui, mute_lbl, None, app.sing_level == 0).clicked() {
                app.sing_level = if app.sing_level == 0 { 100 } else { 0 };
                sing::set_level(app.sing_level as f32 / 100.0);
            }
            if widgets::pill(ui, if app.karaoke_studio { "Hide Studio" } else { "Karaoke Studio" }, None, app.karaoke_studio).clicked() {
                enter_karaoke_studio(app, !app.karaoke_studio);
            }
        });

        export_row(app, ui);

        ui.horizontal(|ui| {
            if widgets::pill(ui, crate::tr!("sing-turn-off"), None, false).clicked() {
                sing::set_on(false);
                app.karaoke_studio = false;
                app.sing_mic.stop();
            }
            let can_reset = app.sing_level != DEFAULT_LEVEL || app.sing_inst_level != 100 || app.transpose != 0;
            ui.add_enabled_ui(can_reset, |ui| {
                if widgets::pill(ui, crate::tr!("sing-reset"), None, false).clicked() {
                    app.sing_level = DEFAULT_LEVEL;
                    app.sing_inst_level = 100;
                    app.transpose = 0;
                    sing::set_level(DEFAULT_LEVEL as f32 / 100.0);
                    sing::set_inst_level(1.0);
                }
            });
        });
    } else {
        text(ui, crate::tr!("sing-intro"), 13.5, theme::text());
        model_picker(ui);
        text(ui, crate::tr!("sing-off-idle"), 12.5, theme::text_dim());
        ui.horizontal_wrapped(|ui| {
            if widgets::pill(ui, crate::tr!("sing-turn-on"), None, true).clicked() {
                if app.sing_level >= 100 {
                    app.sing_level = DEFAULT_LEVEL;
                }
                sing::set_level(app.sing_level as f32 / 100.0);
                sing::set_inst_level(app.sing_inst_level as f32 / 100.0);
                sing::set_on(true);
            }
            if widgets::pill(ui, "Karaoke Studio", None, false).clicked() {
                enter_karaoke_studio(app, true);
            }
        });
    }
}

/// One-click Karaoke Studio: enables Sing at 0% vocals (pure instrumental), opens
/// Now Playing on synced Lyrics, and toggles the floating studio bar.
fn enter_karaoke_studio(app: &mut App, open: bool) {
    app.karaoke_studio = open;
    if open {
        app.sing_level = 0;
        sing::set_level(0.0);
        sing::set_inst_level(app.sing_inst_level as f32 / 100.0);
        sing::set_on(true);
        app.np_open = true;
        app.np_tab = super::NpTab::Lyrics;
    } else {
        app.sing_mic.stop();
    }
}

fn key_transpose_row(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Key shift").font(theme::semibold(13.0)).color(theme::text()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(app.transpose < 6, |ui| {
                if widgets::pill(ui, "+", None, false).clicked() {
                    app.tempo_on = true;
                    app.keep_pitch = true;
                    app.transpose = (app.transpose + 1).clamp(-6, 6);
                }
            });
            let lbl = if app.transpose == 0 {
                "0 st".to_owned()
            } else if app.transpose > 0 {
                format!("+{} st", app.transpose)
            } else {
                format!("{} st", app.transpose)
            };
            ui.label(egui::RichText::new(lbl).font(theme::semibold(12.5)).color(if app.transpose == 0 { theme::text_dim() } else { theme::text() }));
            ui.add_enabled_ui(app.transpose > -6, |ui| {
                if widgets::pill(ui, "−", None, false).clicked() {
                    app.tempo_on = true;
                    app.keep_pitch = true;
                    app.transpose = (app.transpose - 1).clamp(-6, 6);
                }
            });
        });
    });
}

fn start_wav_export(app: &mut App) {
    let Some(track) = app.playing_track().cloned() else {
        app.toast("Play a song first to export its instrumental");
        return;
    };
    let shared = crate::downloads::open(&track.id)
        .or_else(|| crate::audio_cache::open(&crate::data_dir(), &track.id, app.music_premium))
        .or_else(|| app.audio.status.current_shared());
    let Some(shared) = shared else {
        app.toast("Song audio isn't buffered yet — play it for a moment and retry");
        return;
    };
    let artist = track.artists.first().map(|a| a.name.as_str()).unwrap_or("");
    let default_name = sing::export::safe_filename(artist, &track.title);
    let path = super::picking(|| {
        rfd::FileDialog::new()
            .set_title("Export Instrumental WAV")
            .add_filter("WAV Audio", &["wav"])
            .set_file_name(&default_name)
            .save_file()
    });
    let Some(path) = path else { return };
    let model_idx = sing::MODELS.iter().position(|m| m.id == sing::current_model().id).unwrap_or(sing::DEFAULT_MODEL as usize) as u8;
    if !sing::export::start(shared, path, track.title.clone(), 0.0, app.sing_inst_level as f32 / 100.0, model_idx) {
        app.toast("An instrumental export is already running");
    }
}

fn export_row(app: &mut App, ui: &mut Ui) {
    let st = sing::export::status();
    match st {
        sing::export::Status::Running { progress, .. } => {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
            let f = progress.clamp(0.0, 1.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
            ui.painter().rect_filled(bar, 3.0, theme::glass(0.14));
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, bar.height())), 3.0, accent(ui));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Exporting WAV… {}%", (f * 100.0).round())).font(theme::regular(12.0)).color(theme::text_dim()));
                if widgets::pill(ui, "Cancel", None, false).clicked() {
                    sing::export::cancel();
                }
            });
        }
        sing::export::Status::Done { path, title } => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| title.clone());
            app.toast(format!("Saved {name}"));
            sing::export::clear_status();
            ui.horizontal(|ui| {
                if widgets::pill(ui, "Export instrumental .wav", None, false).clicked() {
                    start_wav_export(app);
                }
            });
        }
        sing::export::Status::Failed(err) => {
            text(ui, &format!("Export failed: {err}"), 12.0, theme::RED);
            ui.horizontal(|ui| {
                if widgets::pill(ui, "Retry .wav export", None, false).clicked() {
                    sing::export::clear_status();
                    start_wav_export(app);
                }
            });
        }
        sing::export::Status::Idle => {
            ui.horizontal(|ui| {
                if widgets::pill(ui, "Export instrumental .wav", None, false).clicked() {
                    start_wav_export(app);
                }
            });
        }
    }
}

/// Floating Liquid Glass Karaoke Studio strip shown while `app.karaoke_studio` is active.
/// Houses live status badge, one-click Vocal Mute / Key Shift / WAV export, and the local
/// microphone pitch guide + live stability score ribbon.
pub(super) fn studio_overlay(app: &mut App, ctx: &egui::Context) {
    if !app.karaoke_studio || !sing::supported() {
        return;
    }
    let screen = ctx.content_rect();
    let w = (screen.width() - 48.0).clamp(360.0, 660.0);
    let bottom_margin = 92.0; // floats cleanly above the Now Playing dock
    let area_id = egui::Id::unique("karaoke-studio-bar");
    let is_dark = !theme::light();
    let green = Color32::from_rgb(48, 209, 88);

    let playing = app.playing();
    let mic_snap = app.sing_mic.snapshot();
    if mic_snap.running || (playing && sing::preparing()) || sing::export::is_running() {
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    let radius = theme::corner(22.0);
    let was_open = ctx.read_response(area_id).is_some();
    if was_open && crate::shader::glass_ready() && let Some(prev) = ctx.memory(|m| m.area_rect(area_id)) {
        let layer = egui::LayerId::new(egui::Order::Foreground, area_id);
        let painter = ctx.layer_painter(layer);
        let frost_look = if is_dark { [4.5, 1.55, 1.06] } else { [3.8, 1.25, 1.04] };
        crate::shader::frost(&painter, prev, crate::shader::Frost { look: frost_look, radius, opacity: if is_dark { 1.0 } else { 0.72 }, fade: 0.0 });
    }
    let bar_anchor = pos2(screen.center().x - w * 0.5, screen.bottom() - bottom_margin - if mic_snap.running || mic_snap.voiced_frames > 0 { 132.0 } else { 90.0 });
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .fixed_pos(bar_anchor)
        .show(ctx, |ui| {
            ui.set_width(w);
            let fill = if is_dark {
                Color32::from_rgba_unmultiplied(18, 20, 26, (0.46 * 255.0) as u8)
            } else {
                Color32::from_rgba_unmultiplied(250, 251, 255, (0.72 * 255.0) as u8)
            };
            let rim = if is_dark {
                Color32::from_white_alpha((0.22 * 255.0) as u8)
            } else {
                Color32::from_black_alpha((0.10 * 255.0) as u8)
            };
            let frame = egui::Frame::NONE
                .fill(fill)
                .stroke(egui::Stroke::new(0.75, rim))
                .corner_radius(egui::CornerRadius::same(radius as u8))
                .inner_margin(egui::Margin::symmetric(14, 10));
            let inner = frame.show(ui, |ui| {
                // Header row: status badge, quick vocal toggle, key shift, mic toggle, close.
                ui.horizontal(|ui| {
                    let (badge, bcol) = if !sing::on() {
                        ("Sing Off", theme::text_dim())
                    } else if !playing {
                        ("Paused — press Play", theme::text_dim())
                    } else if sing::preparing() {
                        ("Preparing…", accent(ui))
                    } else if sing::out_of_step() {
                        ("Out of sync", theme::RED)
                    } else if app.sing_level == 0 {
                        ("Instrumental • 0%", green)
                    } else if app.sing_level >= 100 && app.sing_inst_level == 100 {
                        ("Full vocals", theme::text_dim())
                    } else {
                        ("Active", green)
                    };
                    ui.painter().circle_filled(ui.cursor().min + vec2(5.0, 10.0), 4.0, bcol);
                    ui.add_space(13.0);
                    ui.label(egui::RichText::new(format!("Karaoke Studio  •  {badge}")).font(theme::semibold(12.5)).color(theme::text()));

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::pill(ui, "×", None, false).clicked() {
                            app.karaoke_studio = false;
                            app.sing_mic.stop();
                        }
                        if !playing && widgets::pill(ui, "Play", None, true).clicked() {
                            app.toggle();
                        }
                        if widgets::pill(ui, if mic_snap.running { "Mic On" } else { "Mic Guide" }, None, mic_snap.running).clicked() {
                            if mic_snap.running {
                                app.sing_mic.stop();
                            } else {
                                app.sing_mic.start();
                            }
                        }
                        let mute_on = app.sing_level == 0;
                        if widgets::pill(ui, if mute_on { "Vocals 0%" } else { "Mute 0%" }, None, mute_on).clicked() {
                            app.sing_level = if mute_on { DEFAULT_LEVEL } else { 0 };
                            sing::set_level(app.sing_level as f32 / 100.0);
                            sing::set_on(true);
                        }
                    });
                });

                ui.add_space(6.0);

                // Pitch ribbon row (when Mic Guide is active or has an error/score).
                if let Some(err) = &mic_snap.error {
                    ui.label(egui::RichText::new(format!("Mic: {err}")).font(theme::regular(11.5)).color(theme::RED));
                } else if mic_snap.running || mic_snap.voiced_frames > 0 {
                    let ribbon_h = 34.0;
                    let (ribbon, _) = ui.allocate_exact_size(vec2((ui.available_width() - 148.0).max(120.0), ribbon_h), Sense::hover());
                    let track_bg = if is_dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(14) };
                    ui.painter().rect_filled(ribbon, 10.0, track_bg);
                    // Subtle center pitch guide line (C4..C5 reference grid)
                    let mid_y = ribbon.center().y;
                    ui.painter().hline(ribbon.shrink2(vec2(8.0, 0.0)).x_range(), mid_y, egui::Stroke::new(0.75, theme::glass(0.14)));
                    // Rolling pitch trace mapped cleanly into ribbon height (MIDI 45..76 ≈ A2..E5).
                    let hist = &mic_snap.history;
                    if hist.len() > 1 {
                        let step_x = ribbon.width() / (hist.len() - 1) as f32;
                        let mut seg = Vec::<egui::Pos2>::new();
                        for (i, slot) in hist.iter().enumerate() {
                            match slot {
                                Some(midi) => {
                                    let norm = ((midi - 45.0) / 31.0).clamp(0.05, 0.95);
                                    let x = ribbon.left() + i as f32 * step_x;
                                    let y = ribbon.bottom() - norm * ribbon.height();
                                    seg.push(pos2(x, y));
                                }
                                None => {
                                    if seg.len() >= 2 {
                                        ui.painter().add(egui::Shape::line(std::mem::take(&mut seg), egui::Stroke::new(2.2, green)));
                                    } else {
                                        seg.clear();
                                    }
                                }
                            }
                        }
                        if seg.len() >= 2 {
                            ui.painter().add(egui::Shape::line(seg, egui::Stroke::new(2.2, green)));
                        }
                    }
                    // Live note readout + stability score beside the ribbon
                    let badge_rect = Rect::from_min_size(pos2(ribbon.right() + 10.0, ribbon.top()), vec2(138.0, ribbon_h));
                    let note_txt = match &mic_snap.current {
                        Some(s) => {
                            let (_, name, cents) = sing::pitch::hz_to_note(s.hz);
                            format!("{name} {:+.0}¢", cents)
                        }
                        None => "Sing a note…".to_owned(),
                    };
                    ui.painter().text(
                        pos2(badge_rect.left(), badge_rect.top() + 8.0),
                        egui::Align2::LEFT_CENTER,
                        note_txt,
                        theme::semibold(12.5),
                        if mic_snap.current.is_some() { green } else { theme::text_dim() },
                    );
                    ui.painter().text(
                        pos2(badge_rect.left(), badge_rect.bottom() - 8.0),
                        egui::Align2::LEFT_CENTER,
                        format!("On-pitch score: {}%", mic_snap.score),
                        theme::regular(11.0),
                        theme::text_dim(),
                    );
                }

                ui.add_space(4.0);
                // Bottom quick-control row: Key Shift + Instrumental boost + Export WAV.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Key").font(theme::semibold(12.0)).color(theme::text_dim()));
                    ui.add_enabled_ui(app.transpose > -6, |ui| {
                        if widgets::pill(ui, "−", None, false).clicked() {
                            app.tempo_on = true;
                            app.keep_pitch = true;
                            app.transpose = (app.transpose - 1).clamp(-6, 6);
                        }
                    });
                    let klbl = if app.transpose == 0 { "0 st".to_owned() } else { format!("{:+} st", app.transpose) };
                    ui.label(egui::RichText::new(klbl).font(theme::semibold(12.0)).color(if app.transpose == 0 { theme::text_dim() } else { theme::text() }));
                    ui.add_enabled_ui(app.transpose < 6, |ui| {
                        if widgets::pill(ui, "+", None, false).clicked() {
                            app.tempo_on = true;
                            app.keep_pitch = true;
                            app.transpose = (app.transpose + 1).clamp(-6, 6);
                        }
                    });
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(format!("Inst {}%", app.sing_inst_level)).font(theme::regular(12.0)).color(theme::text_dim()));
                    if widgets::pill(ui, "Boost 130%", None, app.sing_inst_level >= 125).clicked() {
                        app.sing_inst_level = if app.sing_inst_level >= 125 { 100 } else { 130 };
                        sing::set_inst_level(app.sing_inst_level as f32 / 100.0);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let exp = sing::export::status();
                        if let sing::export::Status::Running { progress, .. } = exp {
                            if widgets::pill(ui, &format!("WAV {}%", (progress * 100.0).round()), None, true).clicked() {
                                sing::export::cancel();
                            }
                        } else if widgets::pill(ui, "Export .wav", None, false).clicked() {
                            start_wav_export(app);
                        }
                        if mic_snap.voiced_frames > 0 && widgets::pill(ui, "Reset score", None, false).clicked() {
                            app.sing_mic.reset_score();
                        }
                    });
                });
            });
            // Specular crystal rim sheen over the studio bar.
            if crate::shader::glass_ready() {
                theme::liquid_sheen_rect(ui.painter(), inner.response.rect, radius, is_dark, if is_dark { 0.22 } else { 0.14 });
            }
        });
}

/// Which vocals Sing takes out (its model), and what that means. A choice not downloaded yet
/// turns Sing off and shows its download.
fn model_picker(ui: &mut Ui) {
    let label = |m: &sing::Model| if m.id == "kara_2" { crate::tr!("sing-model-lead") } else { crate::tr!("sing-model-all") };
    let cur = sing::current_model();
    // All vocals first: it works on every song.
    let models: Vec<&sing::Model> = sing::MODELS.iter().rev().collect();
    let options: Vec<(&str, bool)> = models.iter().map(|m| (label(m), m.id == cur.id)).collect();
    if let Some(i) = dropdown(ui, label(cur), crate::tr!("sing-model"), &options) {
        sing::set_model(models[i].id);
        if sing::on() && !sing::install::installed() {
            sing::set_on(false);
        }
        ui.ctx().request_repaint();
    }
    let desc = if cur.id == "kara_2" { crate::tr!("sing-model-lead-desc") } else { crate::tr!("sing-model-all-desc") };
    text(ui, desc, 12.5, theme::text_dim());
}

/// Whether the card's dropdown is open.
fn dropdown_id() -> egui::Id {
    egui::Id::unique("sing-model-dropdown")
}

/// The card stays open through clicks while its dropdown is: a click on the dropdown's
/// rows lands outside the card, and would close it.
fn card_close(ctx: &egui::Context) -> egui::PopupCloseBehavior {
    if ctx.data(|d| d.get_temp::<bool>(dropdown_id())).unwrap_or(false) {
        egui::PopupCloseBehavior::IgnoreClicks
    } else {
        egui::PopupCloseBehavior::CloseOnClickOutside
    }
}

/// A dropdown inside the card, full width: which of `options` (label, picked) was clicked.
fn dropdown(ui: &mut Ui, value: &str, name: &str, options: &[(&str, bool)]) -> Option<usize> {
    let w = ui.available_width();
    let btn = super::pages::dropdown_button(ui, value, w, name);
    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(dropdown_id())).unwrap_or(false);
    if btn.clicked() {
        open = !open;
    }
    let mut picked = None;
    widgets::menu_popup_bool(&btn, &mut open).show(|ui| {
        widgets::menu_body(ui, w);
        for (i, &(label, on)) in options.iter().enumerate() {
            if super::pages::option_row(ui, label, on).clicked() {
                picked = Some(i);
                ui.close();
            }
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(dropdown_id(), open));
    picked
}

/// Removing Sing's download: `None` while it runs, then how it went (for the toast).
static REMOVING: Mutex<Option<Option<Result<(), String>>>> = Mutex::new(None);

/// Settings › Storage's row for Sing's download: its size, and Remove.
pub(super) fn storage_row(app: &mut App, ui: &mut Ui) {
    if !sing::supported() {
        return;
    }
    let removing = {
        let mut r = REMOVING.lock().unwrap();
        match r.as_ref() {
            Some(Some(_)) => {
                match r.take().flatten() {
                    Some(Ok(())) => app.toast(crate::tr!("settings-sing-removed")),
                    Some(Err(e)) => app.toast(crate::tr!("settings-sing-remove-failed", error = e)),
                    None => {}
                }
                false
            }
            Some(None) => true,
            None => false,
        }
    };
    // Looked at every couple of seconds, not every frame.
    let id = egui::Id::unique("sing-disk-size");
    let now = ui.input(|i| i.time);
    let size = match ui.ctx().data(|d| d.get_temp::<(f64, u64)>(id)) {
        Some((at, n)) if now - at < 2.0 && !sing::install::running() => n,
        _ => {
            let n = sing::disk_size();
            ui.ctx().data_mut(|d| d.insert_temp(id, (now, n)));
            n
        }
    };
    let desc = if size > 0 { crate::tr!("settings-sing-desc", size = crate::cache::size_text(size)) } else { crate::tr!("settings-sing-none").to_owned() };
    super::pages::divider(ui);
    super::pages::setting_row(ui, crate::tr!("sing"), Some(&desc), |ui| {
        if size > 0 && !removing && widgets::pill(ui, crate::tr!("settings-sing-remove"), None, false).clicked() {
            *REMOVING.lock().unwrap() = Some(None);
            let ctx = ui.ctx().clone();
            std::thread::spawn(move || {
                let res = sing::uninstall().map_err(|e| {
                    log::warn!("sing: couldn't remove it all: {e}");
                    e.to_string()
                });
                *REMOVING.lock().unwrap() = Some(Some(res));
                ctx.data_mut(|d| d.remove_temp::<(f64, u64)>(id));
                ctx.request_repaint();
            });
        }
    });
}

#[cfg(test)]
mod dropdown_tests {
    use egui::{CentralPanel, Event, PointerButton, Pos2, RawInput, Rect, vec2};

    /// What a frame showed: the card, the dropdown, and where its button was.
    struct Seen {
        card: bool,
        menu: bool,
        button: Rect,
    }

    /// The card's popup with the dropdown in it, as `chip` and `card` show them.
    fn frame(ctx: &egui::Context, events: Vec<Event>, open_card: bool, picked: &mut Vec<usize>) -> Seen {
        let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))), events, ..Default::default() };
        let (mut card, mut button) = (false, Rect::NOTHING);
        ctx.run_ui(raw, |ui| {
            CentralPanel::default().show(ui, |ui| {
                let chip = ui.button("Sing");
                let id = egui::Popup::default_response_id(&chip);
                if open_card {
                    egui::Popup::open_id(ui.ctx(), id);
                }
                let shown = super::widgets::menu_popup(&chip).close_behavior(super::card_close(ui.ctx())).show(|ui| {
                    ui.set_width(280.0);
                    ui.label("card");
                    let at = ui.next_widget_position();
                    if let Some(i) = super::dropdown(ui, "All vocals", "Which vocals", &[("All vocals", true), ("Lead vocal only", false)]) {
                        picked.push(i);
                    }
                    button = Rect::from_min_size(at, vec2(ui.available_width(), 36.0));
                    ui.label("more of the card");
                });
                if shown.is_none() {
                    ui.ctx().data_mut(|d| d.remove::<bool>(super::dropdown_id()));
                }
                card = egui::Popup::is_id_open(ui.ctx(), id);
            });
        })
        .textures_delta
        .clear();
        let menu = ctx.data(|d| d.get_temp::<bool>(super::dropdown_id())).unwrap_or(false);
        Seen { card, menu, button }
    }

    fn settle(ctx: &egui::Context, picked: &mut Vec<usize>) -> Seen {
        (0..3).map(|_| frame(ctx, vec![], false, picked)).last().unwrap()
    }

    fn click(ctx: &egui::Context, p: Pos2, picked: &mut Vec<usize>) -> Seen {
        let press = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(ctx, vec![Event::PointerMoved(p)], false, picked);
        frame(ctx, vec![press(true)], false, picked);
        frame(ctx, vec![press(false)], false, picked);
        settle(ctx, picked)
    }

    /// The middle of the open dropdown's second (last) row: the menu on top is the dropdown.
    fn second_row(ctx: &egui::Context) -> Pos2 {
        let menu = ctx.memory(|m| {
            let top = m.areas().top_layer_id(egui::Order::Foreground).expect("a menu is open");
            m.area_rect(top.id).unwrap()
        });
        Pos2::new(menu.center().x, menu.top() + menu.height() * 0.72)
    }

    #[test]
    fn the_dropdown_picks_inside_the_card_and_the_card_stays_open() {
        let ctx = egui::Context::default();
        let mut picked = Vec::new();
        frame(&ctx, vec![], true, &mut picked);
        let s = settle(&ctx, &mut picked);
        assert!(s.card && !s.menu, "the card opens, its dropdown closed");

        let s = click(&ctx, s.button.center(), &mut picked);
        assert!(s.card, "opening the dropdown keeps the card open");
        assert!(s.menu, "the dropdown opens");

        let s = click(&ctx, second_row(&ctx), &mut picked);
        assert_eq!(picked, [1], "the second row was picked");
        assert!(!s.menu, "picking closes the dropdown");
        assert!(s.card, "picking keeps the card open");

        // Opened again, then a click away from both: the dropdown closes, the card stays.
        let s = click(&ctx, s.button.center(), &mut picked);
        assert!(s.menu);
        let s = click(&ctx, Pos2::new(780.0, 580.0), &mut picked);
        assert!(!s.menu && s.card, "a click outside closes the dropdown first");
        let s = click(&ctx, Pos2::new(780.0, 580.0), &mut picked);
        assert!(!s.card, "then the card");
        assert_eq!(picked, [1]);
    }
}
