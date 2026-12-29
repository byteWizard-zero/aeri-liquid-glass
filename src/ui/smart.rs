//! Smart Playback & Power-User suite for Aeri Liquid Glass (`v10.4.0`):
//! - **Timestamp Bookmarks ("Best Parts")**: local `bookmarks.json` pins on the seek bar
//! - **Mood / Energy Radio Bar**: instant queue steering without stopping playback
//! - **Smart Dynamic Playlists**: auto-updated local mixes from `history.db`
//! - **Liquid Glass Listening Card PNG Exporter**: copy/save Discord & Story PNG cards
//! - **Power-User Popover**: one-click dock control for all of the above + A–B looping

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::Receiver;
use egui::epaint::{CornerRadius, Mesh, Vertex};
use egui::{Align2, Color32, ColorImage, FontId, Rect, RichText, Sense, Shape, Stroke, TextureId, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use super::{Action, App, widgets};
use crate::backend::Req;
use crate::model::{Link, Thumb, Track};
use crate::theme::{self, icon};

const BOOKMARKS_FILE: &str = "bookmarks.json";
const MAX_BOOKMARKS_PER_SONG: usize = 24;

// ------------------------------------------------------------------ state

/// One saved moment inside a song.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub secs: f64,
    pub label: String,
    #[serde(default)]
    pub color: u8,
}

impl Bookmark {
    pub fn accent(&self) -> Color32 {
        BOOKMARK_COLORS[self.color as usize % BOOKMARK_COLORS.len()]
    }
}

pub const BOOKMARK_COLORS: [Color32; 5] = [
    Color32::from_rgb(255, 105, 145), // Rose
    Color32::from_rgb(90, 200, 250),  // Sky
    Color32::from_rgb(255, 204, 80),  // Gold
    Color32::from_rgb(168, 128, 255), // Violet
    Color32::from_rgb(76, 224, 179),  // Mint
];

pub const QUICK_TAGS: [&str; 6] = ["Drop", "Chorus", "Solo", "Bridge", "Verse", "Best part"];

/// A mood radio preset that steers the Up Next queue in place.
#[derive(Clone, Copy, Debug)]
pub struct MoodPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub query: &'static str,
    pub accent: Color32,
}

pub const MOODS: [MoodPreset; 5] = [
    MoodPreset { id: "hype", label: "Hype", query: "high energy hype workout hits", accent: Color32::from_rgb(255, 106, 85) },
    MoodPreset { id: "focus", label: "Focus", query: "instrumental lofi focus study beats", accent: Color32::from_rgb(86, 196, 255) },
    MoodPreset { id: "chill", label: "Chill", query: "chill late night ambient indie", accent: Color32::from_rgb(112, 224, 190) },
    MoodPreset { id: "phonk", label: "Phonk", query: "drift phonk brazilian phonk", accent: Color32::from_rgb(196, 114, 255) },
    MoodPreset { id: "slowed", label: "Slowed", query: "slowed reverb atmospheric songs", accent: Color32::from_rgb(255, 168, 92) },
];

/// An auto-generated local playlist derived from `history.db`.
#[derive(Clone, Debug)]
pub struct SmartPlaylist {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: String,
    pub tracks: Vec<Track>,
    pub accent: Color32,
}

/// Top-track row shown on the Liquid Glass Top Tracks PNG card.
#[derive(Clone, Debug)]
pub struct TopRow {
    pub title: String,
    pub artist: String,
    pub plays: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardKind {
    NowPlaying,
    TopTracks,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardFormat {
    Discord,
    Story,
}

impl CardFormat {
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Discord => (1200, 630),
            Self::Story => (1080, 1350),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Discord => "Discord (16:9)",
            Self::Story => "Story (4:5)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardDest {
    Clipboard,
    Save,
}

enum CardDone {
    Copied(ColorImage),
    Saved(PathBuf),
    Cancelled,
    Failed(String),
}

struct CardJob {
    rx: Receiver<CardDone>,
}

/// Runtime state attached to `App`.
pub struct SmartState {
    pub bookmarks: BTreeMap<String, Vec<Bookmark>>,
    bookmarks_loaded: bool,
    pub bookmark_draft: Option<(String, f64, String, u8)>,
    pub active_mood: Option<&'static str>,
    pub pending_mood: Option<(&'static str, u64)>,
    mood_asks: u64,
    pub smart_mixes: Vec<SmartPlaylist>,
    pub mixes_loading: bool,
    mixes_loaded_at: Option<Instant>,
    mixes_rx: Option<Receiver<Vec<SmartPlaylist>>>,
    pub open_mix: Option<&'static str>,
    pub power_open: bool,
    pub card_kind: CardKind,
    pub card_format: CardFormat,
    card_job: Option<CardJob>,
}

impl Default for SmartState {
    fn default() -> Self {
        Self {
            bookmarks: BTreeMap::new(),
            bookmarks_loaded: false,
            bookmark_draft: None,
            active_mood: None,
            pending_mood: None,
            mood_asks: 0,
            smart_mixes: Vec::new(),
            mixes_loading: false,
            mixes_loaded_at: None,
            mixes_rx: None,
            open_mix: None,
            power_open: false,
            card_kind: CardKind::NowPlaying,
            card_format: CardFormat::Discord,
            card_job: None,
        }
    }
}

impl SmartState {
    pub fn ensure_bookmarks(&mut self, data_dir: &Path) {
        if self.bookmarks_loaded {
            return;
        }
        self.bookmarks_loaded = true;
        self.bookmarks = load_bookmarks(&data_dir.join(BOOKMARKS_FILE));
    }

    pub fn add_bookmark(&mut self, data_dir: &Path, song_id: &str, secs: f64, label: &str, color: u8) {
        self.ensure_bookmarks(data_dir);
        let clean = label.trim();
        let name = if clean.is_empty() { "Best part".to_owned() } else { clean.chars().take(36).collect() };
        let list = self.bookmarks.entry(song_id.to_owned()).or_default();
        // Replace an existing bookmark within 1.5 s instead of stacking duplicates.
        if let Some(existing) = list.iter_mut().find(|b| (b.secs - secs).abs() < 1.5) {
            existing.secs = secs.max(0.0);
            existing.label = name;
            existing.color = color % BOOKMARK_COLORS.len() as u8;
        } else {
            if list.len() >= MAX_BOOKMARKS_PER_SONG {
                list.remove(0);
            }
            list.push(Bookmark { secs: secs.max(0.0), label: name, color: color % BOOKMARK_COLORS.len() as u8 });
        }
        list.sort_by(|a, b| a.secs.partial_cmp(&b.secs).unwrap_or(std::cmp::Ordering::Equal));
        save_bookmarks(&data_dir.join(BOOKMARKS_FILE), &self.bookmarks);
    }

    pub fn remove_bookmark(&mut self, data_dir: &Path, song_id: &str, index: usize) {
        self.ensure_bookmarks(data_dir);
        if let Some(list) = self.bookmarks.get_mut(song_id) {
            if index < list.len() {
                list.remove(index);
            }
            if list.is_empty() {
                self.bookmarks.remove(song_id);
            }
            save_bookmarks(&data_dir.join(BOOKMARKS_FILE), &self.bookmarks);
        }
    }

    pub fn song_bookmarks(&mut self, data_dir: &Path, song_id: &str) -> &[Bookmark] {
        self.ensure_bookmarks(data_dir);
        self.bookmarks.get(song_id).map_or(&[], Vec::as_slice)
    }
}

fn load_bookmarks(path: &Path) -> BTreeMap<String, Vec<Bookmark>> {
    let Ok(bytes) = std::fs::read(path) else { return BTreeMap::new() };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_bookmarks(path: &Path, map: &BTreeMap<String, Vec<Bookmark>>) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(json) = serde_json::to_vec_pretty(map) else { return };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

// ------------------------------------------------------------------ app hooks

impl App {
    /// Poll background smart-playlist scan & PNG card export every frame.
    pub(super) fn tick_smart(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.smart.mixes_rx
            && let Ok(mixes) = rx.try_recv()
        {
            self.smart.smart_mixes = mixes;
            self.smart.mixes_loading = false;
            self.smart.mixes_loaded_at = Some(Instant::now());
            self.smart.mixes_rx = None;
            ctx.request_repaint();
        }
        if let Some(job) = &self.smart.card_job
            && let Ok(done) = job.rx.try_recv()
        {
            self.smart.card_job = None;
            match done {
                CardDone::Copied(img) => {
                    ctx.copy_image(img);
                    self.toast("Liquid Glass card copied to clipboard");
                }
                CardDone::Saved(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "card.png".into());
                    match path.parent() {
                        Some(dir) => self.toast_folder(format!("Saved {name}"), dir.to_path_buf()),
                        None => self.toast(format!("Saved {name}")),
                    }
                }
                CardDone::Cancelled => {}
                CardDone::Failed(e) => self.toast(format!("Card export failed: {e}")),
            }
        }
    }

    /// Ask the backend for tracks steering Up Next toward `mood`.
    pub(super) fn steer_mood(&mut self, mood_id: &'static str) {
        if self.smart.active_mood == Some(mood_id) {
            self.smart.active_mood = None;
            self.smart.pending_mood = None;
            self.toast("Mood radio cleared");
            return;
        }
        let Some(preset) = MOODS.iter().find(|m| m.id == mood_id) else { return };
        self.smart.mood_asks += 1;
        let ask = self.smart.mood_asks;
        self.smart.pending_mood = Some((preset.id, ask));
        self.backend.request(Req::MoodRadio { query: preset.query.to_owned(), mood: preset.id.to_owned(), ask });
    }

    /// Apply arriving mood radio tracks without interrupting the currently playing song.
    pub(super) fn take_mood_radio(&mut self, mood: String, tracks: Vec<Track>, ask: u64) {
        if self.smart.pending_mood.is_none_or(|(_, a)| a != ask) {
            return;
        }
        self.smart.pending_mood = None;
        let Some(preset) = MOODS.iter().find(|m| m.id == mood.as_str()) else { return };
        if tracks.is_empty() {
            self.toast(format!("No tracks found for {} mood", preset.label));
            return;
        }
        let seed = self.playing_id().unwrap_or_default().to_owned();
        if self.queue.entries.is_empty() {
            self.queue.entries = tracks.iter().cloned().map(super::queue::Entry::from).collect();
            self.queue.index = Some(0);
            self.smart.active_mood = Some(preset.id);
            self.toast(format!("Mood Radio: {} · {} tracks", preset.label, tracks.len()));
            self.play_current();
            return;
        }
        // Keep everything up to current song + explicitly queued songs; swap only future radio tracks.
        self.queue.take_mix(Some(preset.id), &seed, &tracks);
        self.queue.add_radio(&seed, tracks.clone());
        self.smart.active_mood = Some(preset.id);
        self.toast(format!("Mood Radio: {} · queue steered", preset.label));
    }

    /// Refresh Smart Dynamic Playlists from local `history.db` on a background thread.
    pub(super) fn ensure_smart_mixes(&mut self, force: bool) {
        if self.smart.mixes_loading {
            return;
        }
        let stale = self.smart.mixes_loaded_at.is_none_or(|t| t.elapsed() > Duration::from_secs(90));
        if !force && !stale {
            return;
        }
        let dir = self.backend.data_dir().to_path_buf();
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.smart.mixes_loading = true;
        self.smart.mixes_rx = Some(rx);
        std::thread::Builder::new()
            .name("smart-mixes".into())
            .spawn(move || {
                let mixes = build_smart_mixes(&dir);
                let _ = tx.send(mixes);
            })
            .ok();
    }

    /// Start rendering a Liquid Glass PNG card off the UI thread.
    pub(super) fn export_glass_card(&mut self, ctx: &egui::Context, kind: CardKind, format: CardFormat, dest: CardDest) {
        if self.smart.card_job.is_some() {
            self.toast("Already rendering a card…");
            return;
        }
        let (width, height) = format.size();
        let accent = self.accent_color();
        let font_atlas = ctx.fonts(|f| f.font_image_size());
        let _ = font_atlas;
        let data_dir = self.backend.data_dir().to_path_buf();
        let pos = self.audio.status.position_smooth().as_secs_f32();
        let dur = self.audio.status.duration().map_or(0.0, |d| d.as_secs_f32());
        let current = self.current().cloned();
        let cover_url = current.as_ref().and_then(crate::backend::art_url);
        let cover_img = cover_url.as_deref().and_then(|u| load_cached_art(ctx, u));
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.smart.card_job = Some(CardJob { rx });

        let default_name = match kind {
            CardKind::NowPlaying => {
                let title = current.as_ref().map_or("now-playing", |t| t.title.as_str());
                format!("aeri-{}.png", safe_slug(title))
            }
            CardKind::TopTracks => "aeri-top-tracks.png".to_owned(),
        };

        // Build top tracks right away on worker thread from history.db.
        std::thread::Builder::new()
            .name("glass-card".into())
            .spawn(move || {
                let picked = match dest {
                    CardDest::Clipboard => None,
                    CardDest::Save => {
                        let mut dlg = rfd::FileDialog::new()
                            .set_title("Save Liquid Glass card")
                            .add_filter("PNG", &["png"])
                            .set_file_name(&default_name);
                        if let Some(dirs) = directories::UserDirs::new()
                            && let Some(dir) = dirs.picture_dir().or(dirs.download_dir())
                        {
                            dlg = dlg.set_directory(dir);
                        }
                        match crate::ui::picking(|| dlg.save_file()) {
                            Some(p) => Some(p),
                            None => {
                                let _ = tx.send(CardDone::Cancelled);
                                return;
                            }
                        }
                    }
                };

                let top_rows = if kind == CardKind::TopTracks {
                    query_top_tracks(&data_dir, 5)
                } else {
                    Vec::new()
                };

                let img = render_glass_card(CardSpec {
                    width,
                    height,
                    accent,
                    kind,
                    current: current.as_ref(),
                    cover: cover_img.as_ref(),
                    pos,
                    dur,
                    top_rows: &top_rows,
                });

                if dest == CardDest::Clipboard {
                    let size = [img.width() as usize, img.height() as usize];
                    let _ = tx.send(CardDone::Copied(ColorImage::from_rgba_unmultiplied(size, img.as_raw())));
                    return;
                }
                if let Some(path) = picked {
                    let mut buf = Vec::new();
                    let ok = img.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).and_then(|_| {
                        std::fs::write(&path, buf).map_err(image::ImageError::IoError)
                    });
                    match ok {
                        Ok(()) => {
                            let _ = tx.send(CardDone::Saved(path));
                        }
                        Err(e) => {
                            let _ = tx.send(CardDone::Failed(e.to_string()));
                        }
                    }
                }
            })
            .ok();
    }
}

fn load_cached_art(ctx: &egui::Context, url: &str) -> Option<image::RgbaImage> {
    let near = crate::model::sized(url, 544);
    for candidate in [near.as_str(), url] {
        if let Ok(egui::load::BytesPoll::Ready { bytes, .. }) = ctx.try_load_bytes(candidate)
            && let Ok(decoded) = image::load_from_memory(&bytes)
        {
            return Some(decoded.to_rgba8());
        }
    }
    None
}

fn safe_slug(s: &str) -> String {
    let out: String = s
        .chars()
        .take(36)
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() { "track".to_owned() } else { trimmed.to_owned() }
}

// ------------------------------------------------------------------ bookmarks UI

/// Draws glowing diamond Liquid Glass bookmark pins along the seek bar and handles hover/click/menu.
pub(super) fn paint_bookmarks(app: &mut App, ui: &Ui, line: Rect, total: f32) {
    if total <= 0.0 {
        return;
    }
    let Some(song_id) = app.playing_id().map(str::to_owned) else { return };
    let dir = app.backend.data_dir().to_path_buf();
    let list = app.smart.song_bookmarks(&dir, &song_id).to_vec();
    if list.is_empty() {
        return;
    }

    let over = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, ui.scope_id().with("seek-pins")));
    let mut jump_to = None;
    let mut loop_from = None;
    let mut remove_idx = None;

    for (idx, bm) in list.iter().enumerate() {
        let frac = (bm.secs as f32 / total).clamp(0.0, 1.0);
        let px = line.left() + line.width() * frac;
        let py = line.top() - 7.0;
        let center = pos2(px, py);
        let hit = Rect::from_center_size(center, vec2(14.0, 18.0));
        let resp = ui.interact(hit, ui.scope_id().with(("bm-pin", &song_id, idx)), Sense::click());
        let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.14);
        let col = bm.accent();

        // Stem line into the seek groove.
        over.line_segment([pos2(px, line.top() - 2.0), pos2(px, line.bottom())], Stroke::new(1.5, theme::with_alpha(col, 0.72 + 0.25 * h)));
        // Diamond crystal droplet pin.
        let r = 4.2 + 1.8 * h;
        let pts = vec![pos2(px, py - r), pos2(px + r * 0.85, py), pos2(px, py + r), pos2(px - r * 0.85, py)];
        over.add(Shape::convex_polygon(pts.clone(), theme::with_alpha(col, 0.90), Stroke::new(0.9, Color32::from_white_alpha(200))));
        // Subtle glow halo when hovered.
        if h > 0.05 {
            over.circle_filled(center, r + 4.5 * h, theme::with_alpha(col, 0.24 * h));
        }

        if resp.clicked() {
            jump_to = Some(bm.secs as f32);
        }
        let tip = format!("{} · {}", fmt_mmss(bm.secs), bm.label);
        resp.clone().on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);

        widgets::right_click_menu(&resp).show(|ui| {
            widgets::menu_body(ui, 185.0);
            if widgets::menu_action(ui, Some(icon::PLAY), "Jump here") {
                jump_to = Some(bm.secs as f32);
            }
            if widgets::menu_action(ui, Some(icon::REPEAT), "Loop from here") {
                loop_from = Some(bm.secs as f32);
            }
            widgets::menu_divider(ui);
            if widgets::menu_action(ui, Some(icon::TRASH_2), "Remove bookmark") {
                remove_idx = Some(idx);
            }
        });
    }

    if let Some(t) = jump_to {
        app.actions.push(Action::Seek(t));
    }
    if let Some(t) = loop_from {
        app.actions.push(Action::LoopStart(t));
    }
    if let Some(idx) = remove_idx {
        app.smart.remove_bookmark(&dir, &song_id, idx);
        app.toast("Bookmark removed");
    }
}

/// Quick modal/popover for adding a timestamp bookmark with tag pills.
pub(super) fn bookmark_dialog(app: &mut App, ctx: &egui::Context) {
    let Some((song_id, secs, mut label, mut color)) = app.smart.bookmark_draft.clone() else { return };
    let mut save = false;
    let mut cancel = false;

    let area_id = egui::Id::unique("smart-bookmark-dlg");
    let first_open = ctx.memory(|m| m.area_rect(area_id)).is_none();
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            // Paint subtle Liquid Glass refraction + buttery blur *behind* the dialog frame so text & pills stay razor sharp.
            if crate::shader::glass_ready()
                && let Some(last) = ctx.memory(|m| m.area_rect(area_id))
            {
                crate::shader::frost(
                    ui.painter(),
                    last,
                    crate::shader::Frost { look: [5.5, 1.72, 1.05], radius: 22.0, opacity: 1.0, fade: 0.0 },
                );
            }
            let is_dark = !theme::light();
            let fill = if is_dark { Color32::from_rgba_unmultiplied(16, 16, 26, 132) } else { Color32::from_rgba_unmultiplied(250, 250, 255, 196) };
            let r_frame = egui::Frame::new()
                .fill(fill)
                .corner_radius(CornerRadius::same(22))
                .stroke(theme::glass_rim_stroke(is_dark, false))
                .shadow(theme::glass_shadow(6, 26, 0.34))
                .inner_margin(egui::Margin::same(18));
            r_frame.show(ui, |ui| {
                ui.set_width(310.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Bookmark moment").font(theme::bold(15.5)).color(theme::text()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(fmt_mmss(secs)).font(theme::semibold(13.0)).color(app.accent_color()));
                    });
                });
                ui.add_space(10.0);
                let te = ui.add(
                    egui::TextEdit::singleline(&mut label)
                        .hint_text("Drop, Solo, Chorus…")
                        .desired_width(f32::INFINITY),
                );
                if first_open {
                    te.request_focus();
                }
                if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    save = true;
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for tag in QUICK_TAGS {
                        let on = label.eq_ignore_ascii_case(tag);
                        if widgets::chip(ui, tag, on).clicked() {
                            label = tag.to_owned();
                        }
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    for (i, c) in BOOKMARK_COLORS.iter().enumerate() {
                        let (cr, r) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                        let sel = color as usize == i;
                        ui.painter().circle_filled(cr.center(), if sel { 9.5 } else { 7.5 }, *c);
                        if sel {
                            ui.painter().circle_stroke(cr.center(), 10.5, Stroke::new(1.5, theme::text()));
                        }
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            color = i as u8;
                        }
                    }
                });
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::pill(ui, "Save pin", Some(icon::PIN), true).clicked() {
                        save = true;
                    }
                    if widgets::pill(ui, "Cancel", None, false).clicked() {
                        cancel = true;
                    }
                });
            });
        });

    if save {
        let dir = app.backend.data_dir().to_path_buf();
        app.smart.add_bookmark(&dir, &song_id, secs, &label, color);
        app.smart.bookmark_draft = None;
        app.toast(format!("Pinned {} at {}", if label.trim().is_empty() { "Best part" } else { label.trim() }, fmt_mmss(secs)));
    } else if cancel || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.smart.bookmark_draft = None;
    } else {
        app.smart.bookmark_draft = Some((song_id, secs, label, color));
    }
}

// ------------------------------------------------------------------ mood bar UI

/// Sleek horizontal row of Liquid Glass mood pills to steer Up Next in real time.
pub(super) fn mood_bar(app: &mut App, ui: &mut Ui, pad: f32, salt: &str) {
    if app.jam.guest() || app.phone_plays() {
        return;
    }
    let mut picked = None;
    ui.scope(|ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal()
            .id_salt(("smart-mood-bar", salt))
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for m in MOODS {
                        let on = app.smart.pending_mood.map(|(id, _)| id).or(app.smart.active_mood) == Some(m.id);
                        let resp = mood_pill(ui, m.label, m.accent, on);
                        if resp.clicked() {
                            picked = Some(m.id);
                        }
                    }
                });
            });
    });
    if let Some(id) = picked {
        app.steer_mood(id);
    }
}

fn mood_pill(ui: &mut Ui, label: &str, accent: Color32, on: bool) -> egui::Response {
    let font = theme::semibold(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    let size = vec2(galley.size().x + 22.0, 24.0);
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.14);
    let rad = r.height() * 0.5;
    let fill = if on {
        theme::with_alpha(accent, if theme::light() { 0.88 } else { 0.78 })
    } else {
        theme::glass(if theme::light() { 0.10 + 0.08 * h } else { 0.08 + 0.07 * h })
    };
    ui.painter().rect_filled(r, rad, fill);
    let stroke_c = if on { Color32::from_white_alpha(150) } else { theme::with_alpha(accent, 0.30 + 0.28 * h) };
    ui.painter().rect_stroke(r, rad, Stroke::new(0.85, stroke_c), egui::StrokeKind::Inside);
    let fg = if on { theme::on_fill(accent) } else { theme::lerp_color(theme::text_dim(), theme::text(), 0.4 + 0.6 * h) };
    ui.painter().galley(pos2(r.center().x - galley.size().x * 0.5, r.center().y - galley.size().y * 0.5), galley, fg);
    resp
}

// ------------------------------------------------------------------ power-user popover

/// Compact **Power-User** popover anchored above the dock's sparkle button.
pub(super) fn power_popover(app: &mut App, _ui: &mut Ui, anchor: &egui::Response) {
    let popup = widgets::menu_popup(anchor).align(egui::RectAlign::TOP_END).align_alternatives(&[egui::RectAlign::BOTTOM_END]);
    if anchor.clicked() {
        app.smart.power_open = !app.smart.power_open;
    }
    if !app.smart.power_open {
        return;
    }
    let popup_frame = {
        let is_dark = !theme::light();
        let fill = if is_dark { Color32::from_rgba_unmultiplied(16, 16, 26, 132) } else { Color32::from_rgba_unmultiplied(250, 250, 255, 198) };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(CornerRadius::same(22))
            .stroke(theme::glass_rim_stroke(is_dark, false))
            .shadow(theme::glass_shadow(6, 26, 0.34))
            .inner_margin(egui::Margin::same(16))
    };
    let popup = popup.frame(popup_frame).open(true);
    let shown = popup.show(|ui| {
        ui.set_width(304.0);
        ui.spacing_mut().item_spacing.y = 8.0;

        ui.horizontal(|ui| {
            let (ir, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            widgets::icon_at(ui, ir.center(), icon::SPARKLES, 15.0, app.accent_color());
            ui.add_space(4.0);
            ui.label(RichText::new("Power-User Controls").font(theme::bold(14.0)).color(theme::text()));
        });
        widgets::menu_divider(ui);

        // 1. Mood Radio Bar
        ui.label(RichText::new("MOOD RADIO  ·  STEER UP NEXT").font(theme::semibold(10.5)).color(theme::text_dim()));
        mood_bar(app, ui, 0.0, "power");

        widgets::menu_divider(ui);

        // 2. A-B Section Looper
        let pos = app.audio.status.position_smooth().as_secs_f32();
        let has_song = app.playing_id().is_some();
        ui.label(RichText::new("A–B SECTION LOOPER").font(theme::semibold(10.5)).color(theme::text_dim()));
        ui.horizontal(|ui| {
            ui.add_enabled_ui(has_song, |ui| {
                if widgets::pill(ui, "Set A", None, app.ab_loop().is_some()).clicked() {
                    app.actions.push(Action::LoopStart(pos));
                }
                if widgets::pill(ui, "Set B", None, app.ab_stretch().is_some()).clicked() {
                    app.actions.push(Action::LoopEnd(pos));
                }
                if app.ab_loop().is_some() && widgets::pill(ui, "Clear", Some(icon::X), false).clicked() {
                    app.actions.push(Action::LoopClear);
                }
            });
        });
        if let Some((a, b)) = app.ab_stretch() {
            ui.label(RichText::new(format!("Looping {} – {} ({:.0}s)", fmt_mmss(a), fmt_mmss(b), b - a)).font(theme::regular(11.5)).color(app.accent_color()));
        }

        widgets::menu_divider(ui);

        // 3. Bookmark current moment + 6-Stem 3D Spatial Studio
        ui.horizontal(|ui| {
            ui.add_enabled_ui(has_song, |ui| {
                if widgets::pill(ui, "Pin moment", Some(icon::PIN), false).clicked()
                    && let Some(id) = app.playing_id().map(str::to_owned)
                {
                    app.smart.bookmark_draft = Some((id, pos as f64, "Best part".to_owned(), 0));
                    app.smart.power_open = false;
                }
            });
            if widgets::pill(ui, "3D Spatial", Some(icon::SPARKLES), crate::spatial::on()).clicked() {
                app.spatial_open = true;
                app.smart.power_open = false;
            }
        });

        widgets::menu_divider(ui);

        // 4. Liquid Glass Listening Card PNG Exporter
        ui.label(RichText::new("LIQUID GLASS SHARE CARD").font(theme::semibold(10.5)).color(theme::text_dim()));
        ui.horizontal(|ui| {
            if widgets::chip(ui, "Now Playing", app.smart.card_kind == CardKind::NowPlaying).clicked() {
                app.smart.card_kind = CardKind::NowPlaying;
            }
            if widgets::chip(ui, "Top Tracks", app.smart.card_kind == CardKind::TopTracks).clicked() {
                app.smart.card_kind = CardKind::TopTracks;
            }
        });
        ui.horizontal(|ui| {
            if widgets::chip(ui, CardFormat::Discord.label(), app.smart.card_format == CardFormat::Discord).clicked() {
                app.smart.card_format = CardFormat::Discord;
            }
            if widgets::chip(ui, CardFormat::Story.label(), app.smart.card_format == CardFormat::Story).clicked() {
                app.smart.card_format = CardFormat::Story;
            }
        });
        ui.horizontal(|ui| {
            let busy = app.smart.card_job.is_some();
            ui.add_enabled_ui(!busy, |ui| {
                if widgets::pill(ui, if busy { "Rendering…" } else { "Copy PNG" }, Some(icon::COPY), true).clicked() {
                    let (k, f) = (app.smart.card_kind, app.smart.card_format);
                    app.export_glass_card(ui.ctx(), k, f, CardDest::Clipboard);
                    app.smart.power_open = false;
                }
                if widgets::pill(ui, "Save PNG", Some(icon::DOWNLOAD), false).clicked() {
                    let (k, f) = (app.smart.card_kind, app.smart.card_format);
                    app.export_glass_card(ui.ctx(), k, f, CardDest::Save);
                    app.smart.power_open = false;
                }
            });
        });
    });

    if let Some(inner) = shown
        && inner.response.clicked_elsewhere()
        && !anchor.clicked()
    {
        app.smart.power_open = false;
    }
}

// ------------------------------------------------------------------ smart playlists UI

/// Renders the auto-updating **Smart Mixes** glass shelf at the top of Library › Playlists.
pub(super) fn smart_mixes_shelf(app: &mut App, ui: &mut Ui) {
    app.ensure_smart_mixes(false);
    if app.smart.smart_mixes.is_empty() && !app.smart.mixes_loading {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Smart Mixes").font(theme::bold(17.0)).color(theme::text()));
        ui.add_space(6.0);
        ui.label(RichText::new("Auto-updated from local history").font(theme::regular(12.0)).color(theme::text_dim()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::chip(ui, if app.smart.mixes_loading { "Updating…" } else { "Refresh" }, false).clicked() {
                app.ensure_smart_mixes(true);
            }
        });
    });
    ui.add_space(8.0);

    let mut play_mix = None;
    let mut open_mix = None;
    ui.scope(|ui| {
        ui.style_mut().always_scroll_the_only_direction = true;
        egui::ScrollArea::horizontal()
            .id_salt("smart-mixes-shelf")
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for mix in &app.smart.smart_mixes {
                        let w = 212.0;
                        let h = 92.0;
                        let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        let hov = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.14);
                        let is_dark = !theme::light();
                        // Subtle colored glass card tint — clipped strictly inside the rounded card so nothing bleeds outside.
                        let base = if is_dark { Color32::from_rgba_unmultiplied(18, 18, 28, (88.0 + 38.0 * hov) as u8) } else { Color32::from_rgba_unmultiplied(250, 250, 255, (165.0 + 36.0 * hov) as u8) };
                        ui.painter().rect_filled(r, 18.0, base);
                        // Soft inner accent wash clipped cleanly to card bounds.
                        ui.painter().rect_filled(r, 18.0, theme::with_alpha(mix.accent, 0.14 + 0.08 * hov));
                        ui.painter().rect_stroke(r, 18.0, Stroke::new(0.85, theme::with_alpha(mix.accent, 0.34 + 0.24 * hov)), egui::StrokeKind::Inside);

                        let tx = r.left() + 14.0;
                        ui.painter().text(pos2(tx, r.top() + 20.0), Align2::LEFT_TOP, mix.title, theme::bold(14.0), theme::text());
                        ui.painter().text(pos2(tx, r.top() + 42.0), Align2::LEFT_TOP, &mix.subtitle, theme::regular(11.5), theme::text_dim());
                        ui.painter().text(pos2(tx, r.bottom() - 18.0), Align2::LEFT_CENTER, format!("{} tracks", mix.tracks.len()), theme::semibold(11.0), mix.accent);

                        // Mini play circle on bottom-right.
                        let play_r = Rect::from_center_size(pos2(r.right() - 24.0, r.bottom() - 24.0), vec2(28.0, 28.0));
                        let play_resp = ui.interact(play_r, resp.id.with("play"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        ui.painter().circle_filled(play_r.center(), 14.0, theme::with_alpha(mix.accent, if play_resp.hovered() { 1.0 } else { 0.85 }));
                        widgets::icon_at(ui, play_r.center() + vec2(1.0, 0.0), icon::PLAY, 12.0, theme::on_fill(mix.accent));

                        if play_resp.clicked() {
                            play_mix = Some(mix.tracks.clone());
                        } else if resp.clicked() {
                            open_mix = Some(mix.id);
                        }
                    }
                });
            });
    });

    if let Some(tracks) = play_mix
        && !tracks.is_empty()
    {
        app.actions.push(Action::Play(tracks, 0));
    }
    if let Some(id) = open_mix {
        app.smart.open_mix = Some(id);
    }
    ui.add_space(16.0);
}

/// Detail sheet for an opened Smart Mix.
pub(super) fn smart_mix_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(mix_id) = app.smart.open_mix else { return };
    let Some(mix) = app.smart.smart_mixes.iter().find(|m| m.id == mix_id).cloned() else {
        app.smart.open_mix = None;
        return;
    };
    let mut close = false;
    let mut play_idx = None;
    let mut shuffle = false;

    let area_id = egui::Id::unique("smart-mix-sheet");
    egui::Area::new(area_id)
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            // Paint subtle Liquid Glass refraction + buttery blur *behind* the sheet frame so track rows stay razor sharp.
            if crate::shader::glass_ready()
                && let Some(last) = ctx.memory(|m| m.area_rect(area_id))
            {
                crate::shader::frost(
                    ui.painter(),
                    last,
                    crate::shader::Frost { look: [5.5, 1.72, 1.05], radius: 24.0, opacity: 1.0, fade: 0.0 },
                );
            }
            let is_dark = !theme::light();
            let fill = if is_dark { Color32::from_rgba_unmultiplied(16, 16, 26, 134) } else { Color32::from_rgba_unmultiplied(250, 250, 255, 198) };
            egui::Frame::new()
                .fill(fill)
                .corner_radius(CornerRadius::same(24))
                .stroke(theme::glass_rim_stroke(is_dark, false))
                .shadow(theme::glass_shadow(6, 30, 0.34))
                .inner_margin(egui::Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(480.0);
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.label(RichText::new(mix.title).font(theme::bold(20.0)).color(theme::text()));
                            ui.label(RichText::new(format!("{} · {} tracks", mix.subtitle, mix.tracks.len())).font(theme::regular(12.5)).color(theme::text_dim()));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if widgets::pill(ui, "", Some(icon::X), false).clicked() {
                                close = true;
                            }
                            if widgets::pill(ui, "Shuffle", Some(icon::SHUFFLE), false).clicked() {
                                shuffle = true;
                            }
                            if widgets::pill(ui, "Play", Some(icon::PLAY), true).clicked() {
                                play_idx = Some(0);
                            }
                        });
                    });
                    ui.add_space(10.0);
                    egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                        for (i, t) in mix.tracks.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
                            let h = theme::anim_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.12);
                            if h > 0.01 {
                                ui.painter().rect_filled(r, 10.0, theme::glass(0.08 * h));
                            }
                            ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, format!("{}", i + 1), theme::semibold(12.0), theme::text_dim());
                            let tx = r.left() + 34.0;
                            ui.painter().text(pos2(tx, r.top() + 14.0), Align2::LEFT_CENTER, &t.title, theme::semibold(13.5), theme::text());
                            ui.painter().text(pos2(tx, r.bottom() - 12.0), Align2::LEFT_CENTER, t.artist_line(), theme::regular(11.5), theme::text_dim());
                            if let Some(d) = t.duration {
                                ui.painter().text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, fmt_mmss(d as f64), theme::regular(12.0), theme::text_dim());
                            }
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                play_idx = Some(i);
                            }
                        }
                    });
                });
        });

    if let Some(i) = play_idx {
        app.actions.push(Action::Play(mix.tracks, i));
        app.smart.open_mix = None;
    } else if shuffle {
        app.actions.push(Action::Shuffle(mix.tracks));
        app.smart.open_mix = None;
    } else if close || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.smart.open_mix = None;
    }
}

// ------------------------------------------------------------------ local SQLite smart mixes

struct HistTrack {
    track: Track,
    plays: u64,
    week_plays: u64,
    night_plays: u64,
    finished: u64,
    last_ms: i64,
}

fn build_smart_mixes(data_dir: &Path) -> Vec<SmartPlaylist> {
    let rows = read_history_stats(data_dir);
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    assemble_smart_mixes(rows, now_ms)
}

fn read_history_stats(data_dir: &Path) -> Vec<HistTrack> {
    let Ok(Some(db)) = crate::history::open_read(data_dir) else { return Vec::new() };
    let mut map: HashMap<String, HistTrack> = HashMap::new();
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let week_ago = now_ms - 7 * 86_400_000;

    let sql = "
        SELECT s.id, s.title, s.album_id, s.album, s.length_ms, s.art,
               p.started_ms, p.utc_offset_min, p.heard_ms, p.ended
        FROM plays p
        JOIN songs s ON s.id = p.song_id
        ORDER BY p.started_ms DESC
        LIMIT 2500
    ";
    if let Ok(mut stmt) = db.prepare(sql) {
        let iter = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, String>(9)?,
            ))
        });
        if let Ok(rows) = iter {
            for row in rows.flatten() {
                let (id, title, album_id, album, length_ms, art, started_ms, offset_min, heard_ms, ended) = row;
                let entry = map.entry(id.clone()).or_insert_with(|| HistTrack {
                    track: Track {
                        id: id.clone(),
                        title,
                        artists: Vec::new(),
                        album: album.map(|name| Link { id: album_id, name }),
                        duration: length_ms.and_then(|ms| u32::try_from((ms / 1000).max(0)).ok()),
                        thumbs: art.into_iter().map(|url| Thumb { url, width: 226, height: 226 }).collect(),
                        ..Track::default()
                    },
                    plays: 0,
                    week_plays: 0,
                    night_plays: 0,
                    finished: 0,
                    last_ms: started_ms,
                });
                if crate::history::counts(heard_ms.max(0) as u64, length_ms.map(|l| l.max(0) as u64)) {
                    entry.plays += 1;
                    if started_ms >= week_ago {
                        entry.week_plays += 1;
                    }
                    let local_sec = (started_ms / 1000) + offset_min * 60;
                    let hour = local_sec.rem_euclid(86_400) / 3600;
                    if !(4..22).contains(&hour) {
                        entry.night_plays += 1;
                    }
                    if ended == "done" {
                        entry.finished += 1;
                    }
                }
                if started_ms > entry.last_ms {
                    entry.last_ms = started_ms;
                }
            }
        }
    }

    // Attach artist names.
    if let Ok(mut stmt) = db.prepare("SELECT song_id, artist_id, name FROM song_artists ORDER BY song_id, pos")
        && let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?)))
    {
        for (sid, aid, name) in rows.flatten() {
            if let Some(h) = map.get_mut(&sid) {
                h.track.artists.push(Link { id: aid, name });
            }
        }
    }

    map.into_values().filter(|h| h.plays > 0).collect()
}

fn assemble_smart_mixes(rows: Vec<HistTrack>, now_ms: i64) -> Vec<SmartPlaylist> {
    let mut mixes = Vec::new();
    let fourteen_days_ago = now_ms - 14 * 86_400_000;

    // 1. Heavy Rotation (7d)
    let mut week: Vec<&HistTrack> = rows.iter().filter(|h| h.week_plays > 0).collect();
    week.sort_by(|a, b| b.week_plays.cmp(&a.week_plays).then(b.plays.cmp(&a.plays)));
    if !week.is_empty() {
        mixes.push(SmartPlaylist {
            id: "heavy-rotation",
            title: "Heavy Rotation",
            subtitle: "Most played this week".to_owned(),
            tracks: week.into_iter().take(25).map(|h| h.track.clone()).collect(),
            accent: Color32::from_rgb(255, 98, 128),
        });
    }

    // 2. Late Night Vibes (10 PM–4 AM)
    let mut night: Vec<&HistTrack> = rows.iter().filter(|h| h.night_plays > 0).collect();
    night.sort_by(|a, b| b.night_plays.cmp(&a.night_plays).then(b.plays.cmp(&a.plays)));
    if !night.is_empty() {
        mixes.push(SmartPlaylist {
            id: "late-night",
            title: "Late Night Vibes",
            subtitle: "Your 10 PM – 4 AM rotation".to_owned(),
            tracks: night.into_iter().take(25).map(|h| h.track.clone()).collect(),
            accent: Color32::from_rgb(138, 124, 255),
        });
    }

    // 3. Forgotten Favorites
    let mut old: Vec<&HistTrack> = rows.iter().filter(|h| h.plays >= 2 && h.last_ms < fourteen_days_ago).collect();
    old.sort_by(|a, b| b.plays.cmp(&a.plays).then(a.last_ms.cmp(&b.last_ms)));
    if !old.is_empty() {
        mixes.push(SmartPlaylist {
            id: "forgotten-favorites",
            title: "Forgotten Favorites",
            subtitle: "Revisit past repeats".to_owned(),
            tracks: old.into_iter().take(25).map(|h| h.track.clone()).collect(),
            accent: Color32::from_rgb(255, 196, 86),
        });
    }

    // 4. High Finish Gems
    let mut gems: Vec<&HistTrack> = rows.iter().filter(|h| h.plays >= 2 && (h.finished as f32 / h.plays as f32) >= 0.75).collect();
    gems.sort_by_key(|a| std::cmp::Reverse(a.plays));
    if !gems.is_empty() {
        mixes.push(SmartPlaylist {
            id: "high-finish",
            title: "No-Skip Gems",
            subtitle: "Highest finish rate".to_owned(),
            tracks: gems.into_iter().take(25).map(|h| h.track.clone()).collect(),
            accent: Color32::from_rgb(76, 224, 179),
        });
    }

    // 5. Instrumental & Chill Ready
    let kws = ["instrumental", "phonk", "lofi", "lo-fi", "slowed", "reverb", "beat", "ambient", "synth"];
    let mut inst: Vec<&HistTrack> = rows
        .iter()
        .filter(|h| {
            let low = h.track.title.to_ascii_lowercase();
            kws.iter().any(|k| low.contains(k))
        })
        .collect();
    inst.sort_by_key(|a| std::cmp::Reverse(a.plays));
    if !inst.is_empty() {
        mixes.push(SmartPlaylist {
            id: "instrumental-ready",
            title: "Instrumental & Chill",
            subtitle: "Phonk, slowed & beat cuts".to_owned(),
            tracks: inst.into_iter().take(25).map(|h| h.track.clone()).collect(),
            accent: Color32::from_rgb(90, 200, 250),
        });
    }

    mixes
}

fn query_top_tracks(data_dir: &Path, limit: usize) -> Vec<TopRow> {
    let mut rows = read_history_stats(data_dir);
    rows.sort_by_key(|a| std::cmp::Reverse(a.plays));
    rows.into_iter()
        .take(limit)
        .map(|h| TopRow {
            title: h.track.title.clone(),
            artist: h.track.artist_line(),
            plays: h.plays,
        })
        .collect()
}

// ------------------------------------------------------------------ Liquid Glass PNG card renderer

struct CardSpec<'a> {
    width: u32,
    height: u32,
    accent: Color32,
    kind: CardKind,
    current: Option<&'a Track>,
    cover: Option<&'a image::RgbaImage>,
    pos: f32,
    dur: f32,
    top_rows: &'a [TopRow],
}

fn render_glass_card(spec: CardSpec<'_>) -> image::RgbaImage {
    let CardSpec { width, height, accent, kind, current, cover, pos, dur, top_rows } = spec;
    let (w, h) = (width as f32, height as f32);
    let mut shapes: Vec<Shape> = Vec::new();
    let mut textures: HashMap<TextureId, ColorImage> = HashMap::new();

    // Rich ambient Liquid Glass aurora background gradient.
    let bg_a = Color32::from_rgb(10, 12, 22);
    let bg_b = lerp_c(bg_a, accent, 0.36);
    let bg_c = lerp_c(Color32::from_rgb(16, 18, 34), Color32::from_rgb(76, 180, 255), 0.24);
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex { pos: pos2(0.0, 0.0), uv: pos2(0.0, 0.0), color: bg_b });
    mesh.vertices.push(Vertex { pos: pos2(w, 0.0), uv: pos2(1.0, 0.0), color: bg_c });
    mesh.vertices.push(Vertex { pos: pos2(w, h), uv: pos2(1.0, 1.0), color: bg_a });
    mesh.vertices.push(Vertex { pos: pos2(0.0, h), uv: pos2(0.0, 1.0), color: lerp_c(bg_a, accent, 0.18) });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    shapes.push(Shape::mesh(mesh));

    // Soft glowing aurora orbs behind the glass lens.
    shapes.push(Shape::circle_filled(pos2(w * 0.22, h * 0.24), w * 0.34, theme::with_alpha(accent, 0.34)));
    shapes.push(Shape::circle_filled(pos2(w * 0.80, h * 0.72), w * 0.30, Color32::from_rgba_unmultiplied(92, 188, 255, 62)));

    // Floating crystal glass card frame.
    let pad = (w * 0.06).round();
    let card = Rect::from_min_max(pos2(pad, pad), pos2(w - pad, h - pad));
    let rad = 42.0_f32;
    shapes.push(Shape::rect_filled(card, rad, Color32::from_rgba_unmultiplied(255, 255, 255, 22)));
    // Specular rim & caustic catch.
    shapes.push(Shape::rect_stroke(card, rad, Stroke::new(2.2, Color32::from_rgba_unmultiplied(255, 255, 255, 118)), egui::StrokeKind::Inside));
    shapes.push(Shape::rect_stroke(card.shrink(2.0), (rad - 2.0).max(2.0), Stroke::new(1.0, theme::with_alpha(accent, 0.42)), egui::StrokeKind::Inside));

    // Top-edge specular sheen strip.
    let sheen = Rect::from_min_max(pos2(card.left() + rad, card.top() + 1.5), pos2(card.right() - rad, card.top() + 4.0));
    shapes.push(Shape::rect_filled(sheen, 1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 140)));

    // Optional cover texture.
    let cover_tex = cover.map(|img| {
        let tid = TextureId::User(1);
        let size = [img.width() as usize, img.height() as usize];
        textures.insert(tid, ColorImage::from_rgba_unmultiplied(size, img.as_raw()));
        tid
    });

    // Render using an isolated egui Context for exact text layout into `crate::raster`.
    let ectx = egui::Context::default();
    let mut font_tex = None;
    let _ = ectx.run_ui(egui::RawInput::default(), |ui| {
        let painter = ui.painter();
        let story = height > width;
        let inner = card.shrink(if story { 56.0 } else { 52.0 });

        // Brand badge.
        let badge = painter.layout_no_wrap("AERI LIQUID GLASS".to_owned(), FontId::proportional(20.0), Color32::from_white_alpha(200));
        shapes.push(Shape::galley(pos2(inner.left(), inner.top()), badge, Color32::from_white_alpha(200)));

        match kind {
            CardKind::NowPlaying => {
                let title = current.map_or("Nothing playing", |t| t.title.as_str());
                let artist = current.map_or_else(|| "Start a track in Aeri".to_owned(), Track::artist_line);
                let art_side = if story { inner.width() * 0.80 } else { inner.height() * 0.72 };
                let art_rect = if story {
                    Rect::from_center_size(pos2(inner.center().x, inner.top() + 80.0 + art_side * 0.5), vec2(art_side, art_side))
                } else {
                    Rect::from_min_size(pos2(inner.left(), inner.center().y - art_side * 0.5 + 16.0), vec2(art_side, art_side))
                };
                if let Some(tid) = cover_tex {
                    shapes.push(Shape::image(tid, art_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE));
                } else {
                    shapes.push(Shape::rect_filled(art_rect, 28.0, theme::with_alpha(accent, 0.55)));
                }
                shapes.push(Shape::rect_stroke(art_rect, 28.0, Stroke::new(1.5, Color32::from_white_alpha(120)), egui::StrokeKind::Inside));

                let (tx, ty, tw) = if story {
                    (inner.left(), art_rect.bottom() + 48.0, inner.width())
                } else {
                    (art_rect.right() + 48.0, art_rect.top() + 46.0, inner.right() - art_rect.right() - 48.0)
                };
                let t_g = painter.layout(title.to_owned(), FontId::proportional(if story { 56.0 } else { 52.0 }), Color32::WHITE, tw.max(120.0));
                let t_h = t_g.size().y;
                shapes.push(Shape::galley(pos2(tx, ty), t_g, Color32::WHITE));
                let a_g = painter.layout(artist, FontId::proportional(30.0), Color32::from_white_alpha(205), tw.max(120.0));
                shapes.push(Shape::galley(pos2(tx, ty + t_h + 14.0), a_g, Color32::from_white_alpha(205)));

                // Progress bar pill.
                let bar_y = if story { inner.bottom() - 56.0 } else { art_rect.bottom() - 36.0 };
                let bar = Rect::from_min_size(pos2(tx, bar_y), vec2(tw.max(120.0), 10.0));
                shapes.push(Shape::rect_filled(bar, 5.0, Color32::from_white_alpha(48)));
                let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) } else { 0.35 };
                shapes.push(Shape::rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, 10.0)), 5.0, Color32::WHITE));
                let t_l = painter.layout_no_wrap(fmt_mmss(pos as f64), FontId::proportional(20.0), Color32::from_white_alpha(180));
                let t_r = painter.layout_no_wrap(fmt_mmss(dur as f64), FontId::proportional(20.0), Color32::from_white_alpha(180));
                shapes.push(Shape::galley(pos2(bar.left(), bar.bottom() + 12.0), t_l, Color32::from_white_alpha(180)));
                let tr_w = t_r.size().x;
                shapes.push(Shape::galley(pos2(bar.right() - tr_w, bar.bottom() + 12.0), t_r, Color32::from_white_alpha(180)));
            }
            CardKind::TopTracks => {
                let hdr = painter.layout_no_wrap("Top Tracks".to_owned(), FontId::proportional(54.0), Color32::WHITE);
                shapes.push(Shape::galley(pos2(inner.left(), inner.top() + 52.0), hdr, Color32::WHITE));
                let start_y = inner.top() + 140.0;
                let row_h = ((inner.bottom() - start_y) / 5.0).min(if story { 160.0 } else { 78.0 });
                for (i, row) in top_rows.iter().take(5).enumerate() {
                    let y = start_y + i as f32 * row_h;
                    let rr = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width(), row_h - 10.0));
                    shapes.push(Shape::rect_filled(rr, 16.0, Color32::from_white_alpha(16)));
                    let num = painter.layout_no_wrap(format!("{}", i + 1), FontId::proportional(28.0), accent);
                    shapes.push(Shape::galley(pos2(rr.left() + 20.0, rr.center().y - num.size().y * 0.5), num, accent));
                    let tg = painter.layout_no_wrap(row.title.clone(), FontId::proportional(28.0), Color32::WHITE);
                    shapes.push(Shape::galley(pos2(rr.left() + 68.0, rr.top() + 12.0), tg, Color32::WHITE));
                    let ag = painter.layout_no_wrap(row.artist.clone(), FontId::proportional(20.0), Color32::from_white_alpha(185));
                    shapes.push(Shape::galley(pos2(rr.left() + 68.0, rr.top() + 44.0), ag, Color32::from_white_alpha(185)));
                    let pg = painter.layout_no_wrap(format!("{} plays", row.plays), FontId::proportional(20.0), Color32::from_white_alpha(205));
                    let pw = pg.size().x;
                    shapes.push(Shape::galley(pos2(rr.right() - 22.0 - pw, rr.center().y - pg.size().y * 0.5), pg, Color32::from_white_alpha(205)));
                }
            }
        }
        font_tex = Some(ui.fonts(|f| f.image()));
    });

    if let Some(fimg) = font_tex {
        textures.insert(TextureId::default(), fimg);
    }

    crate::raster::render(width, height, bg_a, shapes, &textures, None)
}

fn lerp_c(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

pub(super) fn fmt_mmss(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmarks_round_trip_and_dedupe_near_same_timestamp() {
        let dir = std::env::temp_dir().join(format!("aeri-bm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = SmartState::default();
        s.add_bookmark(&dir, "vid1", 42.0, "Drop", 0);
        s.add_bookmark(&dir, "vid1", 42.8, "Big Drop", 2);
        s.add_bookmark(&dir, "vid1", 12.0, "Intro", 1);
        assert_eq!(s.bookmarks["vid1"].len(), 2, "nearby pin replaces existing instead of duplicating");
        assert_eq!(s.bookmarks["vid1"][0].label, "Intro");
        assert_eq!(s.bookmarks["vid1"][1].label, "Big Drop");

        let mut reloaded = SmartState::default();
        reloaded.ensure_bookmarks(&dir);
        assert_eq!(reloaded.bookmarks, s.bookmarks);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_mixes_classify_heavy_night_forgotten_and_instrumental() {
        let now_ms: i64 = 100 * 86_400_000;
        let rows = vec![
            HistTrack {
                track: Track { id: "a".into(), title: "Tokyo Drift Phonk".into(), ..Track::default() },
                plays: 6,
                week_plays: 4,
                night_plays: 3,
                finished: 6,
                last_ms: now_ms - 1_000,
            },
            HistTrack {
                track: Track { id: "b".into(), title: "Old Classic".into(), ..Track::default() },
                plays: 5,
                week_plays: 0,
                night_plays: 0,
                finished: 4,
                last_ms: now_ms - 30 * 86_400_000,
            },
        ];
        let mixes = assemble_smart_mixes(rows, now_ms);
        let ids: Vec<&str> = mixes.iter().map(|m| m.id).collect();
        assert!(ids.contains(&"heavy-rotation"));
        assert!(ids.contains(&"late-night"));
        assert!(ids.contains(&"forgotten-favorites"));
        assert!(ids.contains(&"high-finish"));
        assert!(ids.contains(&"instrumental-ready"));
    }

    #[test]
    fn card_sizes_and_slugs_are_valid() {
        assert_eq!(CardFormat::Discord.size(), (1200, 630));
        assert_eq!(CardFormat::Story.size(), (1080, 1350));
        assert_eq!(safe_slug("Sao Paulo X Hollow Purple!"), "sao-paulo-x-hollow-purple");
    }

    #[test]
    fn frost_is_always_painted_before_frame_content() {
        let src = include_str!("smart.rs");
        for fn_name in ["pub(super) fn bookmark_dialog", "pub(super) fn smart_mix_dialog"] {
            let start = src.find(fn_name).expect("dialog exists");
            let rest = &src[start..];
            let frost_pos = rest.find("crate::shader::frost(").expect("frost call exists");
            let frame_pos = rest.find("Frame::new()").expect("frame exists");
            assert!(frost_pos < frame_pos, "{fn_name} must paint shader::frost BEFORE Frame::new().show(...)");
        }
    }
}
