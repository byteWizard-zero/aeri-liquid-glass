#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod installer;
mod shader;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Margin, Pos2, Rect, RichText, Sense, Shape, Stroke,
    StrokeKind, TextureHandle, Vec2, pos2, vec2,
};
use installer::{APP_NAME, APP_VERSION, InstallMsg, InstallOptions};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

const WIN_W: f32 = 760.0;
const WIN_H: f32 = 500.0;
const WIN_RADIUS: f32 = 28.0;

const APPLE_GREEN: Color32 = Color32::from_rgb(0x30, 0xD1, 0x58);
const APPLE_BLUE: Color32 = Color32::from_rgb(0x0A, 0x84, 0xFF);
const APPLE_INDIGO: Color32 = Color32::from_rgb(0x5E, 0x5C, 0xE6);
const APPLE_RED: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Welcome,
    Options,
    Installing,
    Done,
    Error,
}

#[derive(Clone, Copy)]
struct SpringState {
    val: f32,
    vel: f32,
}

impl SpringState {
    fn new(v: f32) -> Self {
        Self { val: v, vel: 0.0 }
    }

    fn step(&mut self, target: f32, dt: f32, response: f32, damping: f32) -> f32 {
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.05) } else { 0.0 };
        if !self.val.is_finite() || !self.vel.is_finite() {
            self.val = target;
            self.vel = 0.0;
            return self.val;
        }
        let omega = std::f32::consts::TAU / response.max(0.05);
        let k = omega * omega;
        let c = 2.0 * damping.clamp(0.05, 2.0) * omega;
        let steps = ((dt / 0.004).ceil() as usize).clamp(1, 8);
        let h = dt / steps as f32;
        for _ in 0..steps {
            let a = (target - self.val) * k - self.vel * c;
            self.vel += a * h;
            self.val += self.vel * h;
        }
        if !self.val.is_finite() || (target - self.val).abs() < 0.001 && self.vel.abs() < 0.01 {
            self.val = target;
            self.vel = 0.0;
        }
        self.val
    }
}

struct SetupApp {
    page: Page,
    page_enter: Instant,
    started: Instant,
    icon_tex: Option<TextureHandle>,
    install_dir_str: String,
    payload_mb: f32,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    register_uninstall: bool,
    launch_after: bool,
    // Install worker state
    rx: Option<Receiver<InstallMsg>>,
    stage: u8,
    status_label: String,
    progress_target: f32,
    progress_spring: SpringState,
    done_mb: f32,
    total_mb: f32,
    installed_exe: Option<PathBuf>,
    error_msg: String,
    smooth_mouse: [f32; 2],
    auto_exit_after_frames: Option<u32>,
}

impl SetupApp {
    fn new(cc: &eframe::CreationContext<'_>, start_page: Page) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.override_text_color = Some(Color32::WHITE);
        cc.egui_ctx.set_visuals(visuals);

        let icon_tex = load_icon_texture(&cc.egui_ctx);
        let payload_mb = installer::payload_size_mb();
        let default_dir = installer::default_install_dir();

        let (stage, status_label, progress_target, done_mb) = if start_page == Page::Installing {
            (1, "Extracting Aeri-Liquid-Glass.exe…".into(), 0.64, payload_mb * 0.64)
        } else {
            (0, "Preparing installer…".into(), 0.0, 0.0)
        };

        let mut progress_spring = SpringState::new(progress_target);
        progress_spring.vel = 0.0;

        Self {
            page: start_page,
            page_enter: Instant::now(),
            started: Instant::now(),
            icon_tex,
            install_dir_str: default_dir.to_string_lossy().into_owned(),
            payload_mb,
            desktop_shortcut: true,
            start_menu_shortcut: true,
            register_uninstall: true,
            launch_after: true,
            rx: None,
            stage,
            status_label,
            progress_target,
            progress_spring,
            done_mb,
            total_mb: payload_mb,
            installed_exe: Some(default_dir.join(installer::EXE_NAME)),
            error_msg: String::new(),
            smooth_mouse: [0.5, 0.5],
            auto_exit_after_frames: None,
        }
    }

    fn go(&mut self, page: Page) {
        self.page = page;
        self.page_enter = Instant::now();
    }

    fn start_install(&mut self) {
        let dir = PathBuf::from(self.install_dir_str.trim());
        if dir.as_os_str().is_empty() {
            self.error_msg = "Please choose a valid installation folder.".into();
            self.go(Page::Error);
            return;
        }
        let opts = InstallOptions {
            install_dir: dir,
            desktop_shortcut: self.desktop_shortcut,
            start_menu_shortcut: self.start_menu_shortcut,
            register_uninstall: self.register_uninstall,
            launch_after: self.launch_after,
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.stage = 0;
        self.status_label = "Preparing Liquid Glass binary…".into();
        self.progress_target = 0.04;
        self.progress_spring = SpringState::new(0.0);
        self.done_mb = 0.0;
        self.total_mb = self.payload_mb;
        self.go(Page::Installing);
        std::thread::spawn(move || installer::run_install(opts, tx));
    }

    fn poll_install(&mut self) {
        let mut finished = None;
        let mut failed = None;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    InstallMsg::Status { stage, label, progress, done_mb, total_mb } => {
                        self.stage = stage;
                        self.status_label = label;
                        self.progress_target = progress.clamp(0.0, 1.0);
                        self.done_mb = done_mb;
                        self.total_mb = total_mb;
                    }
                    InstallMsg::Finished { exe_path } => {
                        self.progress_target = 1.0;
                        self.stage = 3;
                        finished = Some(exe_path);
                    }
                    InstallMsg::Failed(err) => failed = Some(err),
                }
            }
        }
        if let Some(exe) = finished {
            self.rx = None;
            self.installed_exe = Some(exe);
            self.go(Page::Done);
        } else if let Some(err) = failed {
            self.rx = None;
            self.error_msg = err;
            self.go(Page::Error);
        }
    }
}

impl eframe::App for SetupApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_install();

        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
        let t = self.started.elapsed().as_secs_f32();
        let enter_t = (self.page_enter.elapsed().as_secs_f32() / 0.42).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - enter_t).powi(3);
        let slide_y = (1.0 - ease) * 18.0;

        // Smooth mouse tracking for ambient light & optical bezel highlight.
        let target_mouse = ctx.input(|i| i.pointer.hover_pos()).map_or([0.5, 0.35], |p| {
            [(p.x / WIN_W).clamp(0.0, 1.0), (p.y / WIN_H).clamp(0.0, 1.0)]
        });
        let k = 1.0 - (-dt * 7.0).exp();
        self.smooth_mouse[0] += (target_mouse[0] - self.smooth_mouse[0]) * k;
        self.smooth_mouse[1] += (target_mouse[1] - self.smooth_mouse[1]) * k;

        let progress_vis = self.progress_spring.step(self.progress_target, dt, 0.32, 0.85).clamp(0.0, 1.0);
        let mode = match self.page {
            Page::Installing => 1.0,
            Page::Done => 2.0,
            _ => 0.0,
        };

        let full_rect = ui.max_rect();

        // 1. Live GLSL 3.30 aurora + Snell optical glass shell backdrop.
        shader::paint_backdrop(
            ui.painter(),
            full_rect,
            shader::BackdropParams {
                time: t,
                mouse: self.smooth_mouse,
                progress: progress_vis,
                mode,
                radius_px: WIN_RADIUS,
            },
        );

        // 2. Draggable frameless titlebar with custom glass window buttons.
        self.draw_titlebar(ui, full_rect);

        // 3. Content container with smooth slide-in ease.
        let body = Rect::from_min_max(
            pos2(full_rect.left() + 42.0, full_rect.top() + 54.0 + slide_y),
            pos2(full_rect.right() - 42.0, full_rect.bottom() - 28.0 + slide_y),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(body), |ui| {
            ui.set_opacity(ease);
            match self.page {
                Page::Welcome => self.page_welcome(ui, t),
                Page::Options => self.page_options(ui),
                Page::Installing => self.page_installing(ui, progress_vis, t),
                Page::Done => self.page_done(ui, t),
                Page::Error => self.page_error(ui),
            }
        });

        // Continuous silky 60fps aurora & specular sheen.
        ctx.request_repaint();

        if let Some(left) = &mut self.auto_exit_after_frames {
            if *left == 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                *left -= 1;
            }
        }
    }
}

impl SetupApp {
    fn draw_titlebar(&mut self, ui: &mut egui::Ui, full: Rect) {
        let bar = Rect::from_min_size(full.min, vec2(full.width(), 48.0));
        let drag_rect = Rect::from_min_max(bar.min, pos2(bar.right() - 96.0, bar.bottom()));
        let drag = ui.interact(drag_rect, egui::Id::unique("title-drag"), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        // Tiny pill brand tag in top-left.
        let pill_rect = Rect::from_min_size(pos2(bar.left() + 20.0, bar.top() + 14.0), vec2(170.0, 24.0));
        paint_glass_pill(ui.painter(), pill_rect, 12.0, 0.08, 0.0, 0.0);
        ui.painter().circle_filled(pos2(pill_rect.left() + 12.0, pill_rect.center().y), 3.6, APPLE_GREEN);
        ui.painter().text(
            pos2(pill_rect.left() + 22.0, pill_rect.center().y),
            Align2::LEFT_CENTER,
            format!("AERI SETUP  •  v{APP_VERSION}"),
            FontId::proportional(10.5),
            Color32::from_white_alpha(225),
        );

        // Minimize & Close circular glass buttons.
        let close_r = Rect::from_center_size(pos2(bar.right() - 28.0, bar.top() + 26.0), vec2(26.0, 26.0));
        let min_r = Rect::from_center_size(pos2(bar.right() - 62.0, bar.top() + 26.0), vec2(26.0, 26.0));

        if window_button(ui, min_r, "min", false).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if window_button(ui, close_r, "close", true).clicked() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn page_welcome(&mut self, ui: &mut egui::Ui, t: f32) {
        ui.vertical_centered(|ui| {
            ui.add_space(18.0);

            // Floating hero icon inside a luminous crystal squircle with breathing glow.
            let pulse = 0.5 + 0.5 * (t * 2.1).sin();
            let (badge_rect, _) = ui.allocate_exact_size(vec2(106.0, 106.0), Sense::hover());
            let c = badge_rect.center();
            ui.painter().circle_filled(c, 64.0 + pulse * 8.0, Color32::from_rgba_unmultiplied(10, 132, 255, (28.0 + 18.0 * pulse) as u8));
            ui.painter().circle_filled(c, 52.0 + pulse * 4.0, Color32::from_rgba_unmultiplied(94, 92, 230, (34.0 + 14.0 * pulse) as u8));
            paint_glass_pill(ui.painter(), badge_rect, 28.0, 0.14, 0.35, 0.15);
            if let Some(tex) = &self.icon_tex {
                let img_r = badge_rect.shrink(14.0);
                ui.painter().image(
                    tex.id(),
                    img_r,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            ui.add_space(20.0);
            ui.label(
                RichText::new(APP_NAME)
                    .font(FontId::proportional(36.0))
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("Refractive desktop music player — optical glass, aurora waves & spring physics.")
                    .font(FontId::proportional(14.5))
                    .color(Color32::from_white_alpha(205)),
            );

            ui.add_space(22.0);
            // 3 delicate floating feature pills.
            ui.horizontal(|ui| {
                let total_w = 3.0 * 144.0 + 2.0 * 12.0;
                ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                feature_chip(ui, "Snell Refraction", APPLE_BLUE, 144.0);
                ui.add_space(12.0);
                feature_chip(ui, "Jelly Controls", APPLE_GREEN, 144.0);
                ui.add_space(12.0);
                feature_chip(ui, "Zero-Admin Setup", APPLE_INDIGO, 144.0);
            });

            ui.add_space(34.0);
            if primary_glass_button(ui, "Get Started", vec2(226.0, 50.0), APPLE_BLUE, t).clicked() {
                self.go(Page::Options);
            }
            ui.add_space(12.0);
            let quick = ui.add(
                egui::Label::new(
                    RichText::new(format!("Quick install ({:.1} MB) • Leaves stock Aeri untouched", self.payload_mb))
                        .font(FontId::proportional(12.0))
                        .color(Color32::from_white_alpha(165)),
                )
                .sense(Sense::click()),
            );
            if quick.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if quick.clicked() {
                self.start_install();
            }
        });
    }

    fn page_options(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Customize Installation")
                    .font(FontId::proportional(25.0))
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let pill = Rect::from_min_size(ui.cursor().min, vec2(88.0, 26.0));
                let (r, _) = ui.allocate_exact_size(pill.size(), Sense::hover());
                paint_glass_pill(ui.painter(), r, 13.0, 0.10, 0.0, 0.0);
                ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{:.1} MB", self.payload_mb), FontId::proportional(12.0), Color32::from_white_alpha(230));
            });
        });
        ui.label(
            RichText::new("Pick your folder and drag or click the Liquid Glass switches.")
                .font(FontId::proportional(13.0))
                .color(Color32::from_white_alpha(180)),
        );
        ui.add_space(16.0);

        // Install location glass capsule bar.
        ui.label(
            RichText::new("INSTALL LOCATION")
                .font(FontId::proportional(10.5))
                .color(Color32::from_white_alpha(165)),
        );
        ui.add_space(5.0);
        let row_h = 44.0;
        let browse_w = 104.0;
        let path_w = (ui.available_width() - browse_w - 10.0).max(200.0);
        ui.horizontal(|ui| {
            let (pr, _) = ui.allocate_exact_size(vec2(path_w, row_h), Sense::hover());
            paint_glass_pill(ui.painter(), pr, 22.0, 0.09, 0.0, 0.0);
            let inner = pr.shrink2(vec2(16.0, 8.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                ui.add_sized(
                    inner.size(),
                    egui::TextEdit::singleline(&mut self.install_dir_str)
                        .frame(egui::Frame::NONE)
                        .font(FontId::proportional(13.0))
                        .text_color(Color32::WHITE),
                );
            });
            ui.add_space(10.0);
            if secondary_glass_button(ui, "Browse…", vec2(browse_w, row_h)).clicked()
                && let Some(folder) = rfd::FileDialog::new().set_title("Choose install folder").pick_folder()
            {
                self.install_dir_str = folder.join("Aeri-Liquid-Glass").to_string_lossy().into_owned();
            }
        });

        ui.add_space(10.0);

        // Clean borderless switch list (no nested glass-in-glass boxes!).
        toggle_row(ui, "desktop", &mut self.desktop_shortcut, "Create Desktop shortcut", "Pin Aeri Liquid Glass to your Desktop");
        hairline_divider(ui);
        toggle_row(ui, "startmenu", &mut self.start_menu_shortcut, "Create Start Menu shortcut", "Find Aeri instantly from Windows Search");
        hairline_divider(ui);
        toggle_row(ui, "uninstall", &mut self.register_uninstall, "Register in Apps & Features", "Per-user HKCU entry for clean one-click uninstall");
        hairline_divider(ui);
        toggle_row(ui, "launch", &mut self.launch_after, "Launch Aeri after install", "Jump straight into the Liquid Glass player");

        ui.add_space(18.0);
        let t = self.started.elapsed().as_secs_f32();
        ui.horizontal(|ui| {
            if secondary_glass_button(ui, "Back", vec2(118.0, 44.0)).clicked() {
                self.go(Page::Welcome);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary_glass_button(ui, "Install Aeri", vec2(198.0, 44.0), APPLE_GREEN, t).clicked() {
                    self.start_install();
                }
            });
        });
    }

    fn page_installing(&mut self, ui: &mut egui::Ui, progress: f32, t: f32) {
        ui.vertical_centered(|ui| {
            ui.add_space(26.0);

            // Pulsing glowing icon ring.
            let (hr, _) = ui.allocate_exact_size(vec2(92.0, 92.0), Sense::hover());
            let c = hr.center();
            let ring_p = 0.5 + 0.5 * (t * 3.8).sin();
            ui.painter().circle_stroke(c, 44.0 + ring_p * 8.0, Stroke::new(2.0, Color32::from_rgba_unmultiplied(10, 132, 255, (120.0 * (1.0 - ring_p * 0.6)) as u8)));
            paint_glass_pill(ui.painter(), hr, 26.0, 0.14, 0.4, 0.2);
            if let Some(tex) = &self.icon_tex {
                ui.painter().image(
                    tex.id(),
                    hr.shrink(14.0),
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }

            ui.add_space(22.0);
            ui.label(
                RichText::new("Installing Liquid Glass…")
                    .font(FontId::proportional(26.0))
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(&self.status_label)
                    .font(FontId::proportional(13.5))
                    .color(Color32::from_white_alpha(200)),
            );

            ui.add_space(28.0);
            // Flashy optical glass progress bar with electric gradient + crystal droplet head.
            let bar_w = 560.0;
            let bar_h = 22.0;
            let (bar, _) = ui.allocate_exact_size(vec2(bar_w, bar_h), Sense::hover());
            let r = bar_h * 0.5;
            ui.painter().rect_filled(bar, r, Color32::from_white_alpha(26));
            ui.painter().rect_stroke(bar, r, Stroke::new(1.0, Color32::from_white_alpha(52)), StrokeKind::Inside);

            let fill_w = (bar.width() * progress.clamp(0.02, 1.0)).max(bar_h);
            let fill = Rect::from_min_size(bar.min, vec2(fill_w, bar_h));
            paint_gradient_capsule(ui.painter(), fill, r, APPLE_BLUE, APPLE_INDIGO, APPLE_GREEN, t);

            // Crystal magnifying droplet riding the leading edge!
            let knob_c = pos2(fill.right() - r, bar.center().y);
            let knob = Rect::from_center_size(knob_c, vec2(32.0, 30.0));
            ui.painter().circle_filled(knob_c, 19.0, Color32::from_rgba_unmultiplied(48, 209, 88, 48));
            paint_glass_pill(ui.painter(), knob, 15.0, 0.22, 0.85, 0.5);

            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("{:>3}%   •   {:.1} / {:.1} MB", (progress * 100.0).round() as u32, self.done_mb, self.total_mb))
                    .font(FontId::proportional(13.0))
                    .color(Color32::from_white_alpha(220)),
            );

            ui.add_space(32.0);
            // 4 live stage pills.
            ui.horizontal(|ui| {
                let total_w = 4.0 * 116.0 + 3.0 * 12.0;
                ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                for (idx, label) in ["1. Extract", "2. Shortcuts", "3. Registry", "4. Ready"].iter().enumerate() {
                    let active = idx as u8 <= self.stage;
                    let col = if idx as u8 == self.stage { APPLE_BLUE } else if active { APPLE_GREEN } else { Color32::from_white_alpha(110) };
                    let (sr, _) = ui.allocate_exact_size(vec2(116.0, 30.0), Sense::hover());
                    paint_glass_pill(ui.painter(), sr, 15.0, if active { 0.14 } else { 0.05 }, if idx as u8 == self.stage { 0.65 } else { 0.0 }, 0.0);
                    ui.painter().text(sr.center(), Align2::CENTER_CENTER, *label, FontId::proportional(12.0), col);
                    if idx < 3 {
                        ui.add_space(12.0);
                    }
                }
            });
        });
    }

    fn page_done(&mut self, ui: &mut egui::Ui, t: f32) {
        let pop = (self.page_enter.elapsed().as_secs_f32() / 0.45).clamp(0.0, 1.0);
        let scale = 0.5 + 0.5 * (1.0 - (1.0 - pop).powi(3)) + (pop * std::f32::consts::PI).sin() * 0.08 * (1.0 - pop);

        ui.vertical_centered(|ui| {
            ui.add_space(30.0);

            let (orb_r, _) = ui.allocate_exact_size(vec2(104.0, 104.0), Sense::hover());
            let c = orb_r.center();
            let rad = 46.0 * scale;
            let pulse = 0.5 + 0.5 * (t * 2.5).sin();
            ui.painter().circle_filled(c, rad + 18.0 + pulse * 8.0, Color32::from_rgba_unmultiplied(48, 209, 88, 38));
            ui.painter().circle_filled(c, rad, APPLE_GREEN);
            ui.painter().circle_stroke(c, rad, Stroke::new(1.5, Color32::from_white_alpha(150)));
            // Crisp white checkmark.
            let pts = vec![
                c + vec2(-16.0 * scale, 1.0 * scale),
                c + vec2(-4.0 * scale, 13.0 * scale),
                c + vec2(18.0 * scale, -12.0 * scale),
            ];
            ui.painter().add(Shape::line(pts, Stroke::new(5.5 * scale, Color32::WHITE)));

            ui.add_space(22.0);
            ui.label(
                RichText::new("You're all set!")
                    .font(FontId::proportional(33.0))
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("{APP_NAME} v{APP_VERSION} is installed and ready."))
                    .font(FontId::proportional(14.5))
                    .color(Color32::from_white_alpha(210)),
            );
            ui.add_space(16.0);

            let (pill_r, _) = ui.allocate_exact_size(vec2(520.0, 36.0), Sense::hover());
            paint_glass_pill(ui.painter(), pill_r, 18.0, 0.08, 0.0, 0.0);
            ui.painter().text(
                pill_r.center(),
                Align2::CENTER_CENTER,
                self.installed_exe.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
                FontId::proportional(12.0),
                Color32::from_white_alpha(215),
            );

            ui.add_space(34.0);
            ui.horizontal(|ui| {
                let total_w = 186.0 + 14.0 + 136.0 + 14.0 + 112.0;
                ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                if primary_glass_button(ui, "Launch Aeri", vec2(186.0, 48.0), APPLE_GREEN, t).clicked() {
                    if let Some(exe) = &self.installed_exe {
                        installer::launch_installed(exe);
                    }
                    self.auto_exit_after_frames = Some(2);
                }
                ui.add_space(14.0);
                if secondary_glass_button(ui, "Open Folder", vec2(136.0, 48.0)).clicked()
                    && let Some(dir) = self.installed_exe.as_ref().and_then(|p| p.parent())
                {
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
                ui.add_space(14.0);
                if secondary_glass_button(ui, "Finish", vec2(112.0, 48.0)).clicked() {
                    if self.launch_after
                        && let Some(exe) = &self.installed_exe
                    {
                        installer::launch_installed(exe);
                    }
                    self.auto_exit_after_frames = Some(2);
                }
            });
        });
    }

    fn page_error(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(48.0);
            let (orb, _) = ui.allocate_exact_size(vec2(78.0, 78.0), Sense::hover());
            ui.painter().circle_filled(orb.center(), 36.0, APPLE_RED);
            ui.painter().text(orb.center(), Align2::CENTER_CENTER, "!", FontId::proportional(38.0), Color32::WHITE);
            ui.add_space(18.0);
            ui.label(RichText::new("Installation Failed").font(FontId::proportional(26.0)).strong().color(Color32::WHITE));
            ui.add_space(10.0);
            ui.label(RichText::new(&self.error_msg).font(FontId::proportional(13.5)).color(Color32::from_white_alpha(210)));
            ui.add_space(28.0);
            if secondary_glass_button(ui, "Try Again", vec2(150.0, 44.0)).clicked() {
                self.go(Page::Options);
            }
        });
    }
}

fn paint_glass_pill(painter: &egui::Painter, rect: Rect, r: f32, fill_a: f32, hovered: f32, active: f32) {
    let r = r.min(rect.width().min(rect.height()) * 0.5);
    let a = (fill_a + hovered * 0.05 + active * 0.06).clamp(0.03, 0.34);
    // Soft elevation shadow.
    painter.rect_filled(rect.translate(vec2(0.0, 6.0)).expand(2.0), r + 2.0, Color32::from_black_alpha(62));
    // Clear translucent glass body.
    painter.rect_filled(rect, r, Color32::from_rgba_unmultiplied(245, 248, 255, (a * 255.0) as u8));
    // Silky top interior sheen.
    if rect.width() > 14.0 && rect.height() > 10.0 {
        let inset = (r * 0.55).min(rect.width() * 0.3);
        let left = rect.left() + inset;
        let right = rect.right() - inset;
        let top = rect.top() + 0.8;
        let bot = (top + rect.height() * 0.44).min(rect.bottom() - 1.0);
        let peak = Color32::from_white_alpha(((0.18 + hovered * 0.14) * 255.0) as u8);
        let mut m = egui::Mesh::default();
        m.vertices.push(egui::epaint::Vertex { pos: pos2(left, top), uv: Pos2::ZERO, color: Color32::TRANSPARENT });
        m.vertices.push(egui::epaint::Vertex { pos: pos2(rect.center().x, top), uv: Pos2::ZERO, color: peak });
        m.vertices.push(egui::epaint::Vertex { pos: pos2(right, top), uv: Pos2::ZERO, color: Color32::TRANSPARENT });
        m.vertices.push(egui::epaint::Vertex { pos: pos2(left, bot), uv: Pos2::ZERO, color: Color32::TRANSPARENT });
        m.vertices.push(egui::epaint::Vertex { pos: pos2(rect.center().x, bot), uv: Pos2::ZERO, color: Color32::TRANSPARENT });
        m.vertices.push(egui::epaint::Vertex { pos: pos2(right, bot), uv: Pos2::ZERO, color: Color32::TRANSPARENT });
        m.indices.extend_from_slice(&[0, 1, 3, 1, 4, 3, 1, 2, 4, 2, 5, 4]);
        painter.add(Shape::mesh(m));
    }
    // Single seamless anti-aliased hairline rim.
    let rim_a = (0.20 + hovered * 0.18 + active * 0.22).min(0.62);
    painter.rect_stroke(rect, r, Stroke::new(0.95, Color32::from_white_alpha((rim_a * 255.0) as u8)), StrokeKind::Inside);
}

fn paint_gradient_capsule(painter: &egui::Painter, rect: Rect, r: f32, c0: Color32, c1: Color32, c2: Color32, t: f32) {
    let steps = 28;
    let r = r.min(rect.height() * 0.5);
    painter.rect_filled(rect, r, c0);
    // Clip gradient strip inside rounded pill using crisp sub-slices inside straight body + end caps.
    let w = rect.width().max(1.0);
    let mut mesh = egui::Mesh::default();
    let sample = |u: f32| {
        if u < 0.5 {
            lerp_color(c0, c1, u * 2.0)
        } else {
            lerp_color(c1, c2, (u - 0.5) * 2.0)
        }
    };
    let shimmer_x = ((t * 0.55) % 1.4) - 0.2;
    for i in 0..=steps {
        let u = i as f32 / steps as f32;
        let x = rect.left() + u * w;
        let dist = ((x - rect.left()) / w - shimmer_x).abs();
        let boost = (-(dist * dist) * 48.0).exp() * 0.35;
        let base = sample(u);
        let col = lerp_color(base, Color32::WHITE, boost);
        // Capsule vertical chord so ends round seamlessly!
        let dy = if x - rect.left() < r {
            let dx = r - (x - rect.left());
            (r * r - dx * dx).max(0.0).sqrt()
        } else if rect.right() - x < r {
            let dx = r - (rect.right() - x);
            (r * r - dx * dx).max(0.0).sqrt()
        } else {
            r
        };
        let cy = rect.center().y;
        mesh.vertices.push(egui::epaint::Vertex { pos: pos2(x, cy - dy), uv: Pos2::ZERO, color: col });
        mesh.vertices.push(egui::epaint::Vertex { pos: pos2(x, cy + dy), uv: Pos2::ZERO, color: col });
        if i > 0 {
            let v = (i * 2) as u32;
            mesh.indices.extend_from_slice(&[v - 2, v - 1, v, v - 1, v + 1, v]);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.rect_stroke(rect, r, Stroke::new(1.0, Color32::from_white_alpha(110)), StrokeKind::Inside);
}

fn feature_chip(ui: &mut egui::Ui, label: &str, dot: Color32, w: f32) {
    let (r, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
    let h = spring_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.22, 0.8);
    paint_glass_pill(ui.painter(), r, 17.0, 0.08, h, 0.0);
    ui.painter().circle_filled(pos2(r.left() + 18.0, r.center().y), 4.0, dot);
    ui.painter().text(pos2(r.left() + 30.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.2), Color32::from_white_alpha(235));
}

fn window_button(ui: &mut egui::Ui, rect: Rect, kind: &str, is_close: bool) -> egui::Response {
    let resp = ui.interact(rect, egui::Id::unique(("winbtn", kind)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    let h = spring_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.18, 0.85);
    let tint = if is_close && h > 0.05 {
        Color32::from_rgba_unmultiplied(255, 69, 58, (180.0 * h) as u8)
    } else {
        Color32::from_white_alpha(((0.09 + 0.14 * h) * 255.0) as u8)
    };
    ui.painter().circle_filled(rect.center(), rect.width() * 0.5, tint);
    ui.painter().circle_stroke(rect.center(), rect.width() * 0.5, Stroke::new(0.8, Color32::from_white_alpha(((0.18 + 0.22 * h) * 255.0) as u8)));
    let c = rect.center();
    let s = Stroke::new(1.5, Color32::from_white_alpha(230));
    if is_close {
        ui.painter().line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], s);
        ui.painter().line_segment([c + vec2(4.0, -4.0), c + vec2(-4.0, 4.0)], s);
    } else {
        ui.painter().line_segment([c + vec2(-4.5, 0.5), c + vec2(4.5, 0.5)], s);
    }
    resp
}

fn primary_glass_button(ui: &mut egui::Ui, label: &str, size: Vec2, accent: Color32, t: f32) -> egui::Response {
    let (base, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let h = spring_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.22, 0.72);
    let p = spring_bool(ui.ctx(), resp.id.with("p"), resp.is_pointer_button_down_on(), 0.18, 0.55);
    let scale = 1.0 + h * 0.05 - p * 0.09;
    let rect = Rect::from_center_size(base.center(), size * scale);
    let r = rect.height() * 0.5;
    // Ambient accent glow.
    ui.painter().rect_filled(rect.translate(vec2(0.0, 6.0)).expand(5.0), r + 5.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), ((0.28 + 0.18 * h) * 255.0) as u8));
    // Luminous liquid body with gentle shimmer.
    let shimmer = 0.5 + 0.5 * (t * 2.4).sin();
    let end = lerp_color(accent, Color32::WHITE, 0.14 + shimmer * 0.08 + h * 0.08);
    paint_gradient_capsule(ui.painter(), rect, r, accent, end, accent, t * 0.8);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(15.0), Color32::WHITE);
    resp
}

fn secondary_glass_button(ui: &mut egui::Ui, label: &str, size: Vec2) -> egui::Response {
    let (base, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let h = spring_bool(ui.ctx(), resp.id.with("h"), resp.hovered(), 0.22, 0.75);
    let p = spring_bool(ui.ctx(), resp.id.with("p"), resp.is_pointer_button_down_on(), 0.18, 0.6);
    let rect = Rect::from_center_size(base.center(), size * (1.0 + h * 0.04 - p * 0.07));
    paint_glass_pill(ui.painter(), rect, rect.height() * 0.5, 0.09, h, p);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(13.5), Color32::from_white_alpha(238));
    resp
}

fn hairline_divider(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, Color32::from_white_alpha(24));
}

/// Big lush draggable Apple Liquid Glass toggle row (`62×32 px` track).
/// All `Response` reads happen strictly OUTSIDE `ctx.data_mut` so there is zero deadlock.
fn toggle_row(ui: &mut egui::Ui, id_key: &str, on: &mut bool, title: &str, desc: &str) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click_and_drag());
    let track = Rect::from_center_size(pos2(rect.right() - 34.0, rect.center().y), vec2(62.0, 32.0));
    let knob_w = 38.0_f32;
    let pad = 3.0_f32;
    let left_x = track.left() + pad + knob_w * 0.5;
    let right_x = track.right() - pad - knob_w * 0.5;
    let travel = (right_x - left_x).max(1.0);

    // Read all Response/input state BEFORE acquiring Context write lock!
    let drag_started = resp.drag_started();
    let dragged = resp.dragged();
    let clicked = resp.clicked();
    let hovered = resp.hovered();
    let down = resp.is_pointer_button_down_on();
    let pointer_x = if drag_started || dragged {
        resp.interact_pointer_pos().map(|p| p.x)
    } else {
        None
    };
    let dt = ui.ctx().input(|i| i.unstable_dt).clamp(0.001, 0.05);
    let state_id = egui::Id::unique(("setup-toggle", id_key));

    #[derive(Clone, Copy)]
    struct ToggleState {
        spring: SpringState,
        dragging: bool,
        drag_t: f32,
        drag_vel: f32,
        last_x: f32,
    }
    let init = if *on { 1.0 } else { 0.0 };
    let (t_raw, dragging, vel, flipped) = ui.ctx().data_mut(|d| {
        let st = d.get_temp_mut_or_insert_with(state_id, || ToggleState {
            spring: SpringState::new(init),
            dragging: false,
            drag_t: init,
            drag_vel: 0.0,
            last_x: 0.0,
        });
        let mut flipped = None;
        if drag_started {
            st.dragging = true;
            st.drag_t = st.spring.val.clamp(0.0, 1.0);
            st.drag_vel = 0.0;
            st.last_x = pointer_x.unwrap_or(track.center().x);
        }
        if st.dragging && dragged {
            if let Some(px) = pointer_x {
                let raw_t = ((px - left_x) / travel).clamp(0.0, 1.0);
                let dx = px - st.last_x;
                st.last_x = px;
                st.drag_vel = (st.drag_vel * 0.65 + (dx / (travel * dt)) * 0.35).clamp(-10.0, 10.0);
                st.drag_t += (raw_t - st.drag_t) * (1.0 - (-dt * 28.0).exp());
                st.spring.val = st.drag_t;
                st.spring.vel = st.drag_vel * 0.55;
            }
            return (st.drag_t, true, st.drag_vel, None);
        }
        if st.dragging {
            st.dragging = false;
            let commit = (st.drag_t + st.drag_vel * 0.12) >= 0.5;
            if commit != *on {
                flipped = Some(commit);
            }
            st.spring.vel = st.drag_vel.clamp(-5.0, 5.0);
            let target = if commit { 1.0 } else { 0.0 };
            let v = st.spring.step(target, dt, 0.34, 0.68);
            return (v, false, st.spring.vel, flipped);
        }
        if clicked {
            flipped = Some(!*on);
        }
        let target = if flipped.unwrap_or(*on) { 1.0 } else { 0.0 };
        let v = st.spring.step(target, dt, 0.34, 0.68);
        (v, false, st.spring.vel, flipped)
    });
    if let Some(next) = flipped {
        *on = next;
    }
    let resp_id = resp.id;
    let _ = resp.on_hover_cursor(if dragging { CursorIcon::Grabbing } else { CursorIcon::PointingHand });

    let h = spring_bool(ui.ctx(), resp_id.with("h"), hovered || dragging, 0.2, 0.85);
    if h > 0.02 {
        ui.painter().rect_filled(rect.expand2(vec2(6.0, -2.0)), 12.0, Color32::from_white_alpha((0.055 * h * 255.0) as u8));
    }

    // Labels on the left.
    ui.painter().text(pos2(rect.left() + 4.0, rect.center().y - 8.5), Align2::LEFT_CENTER, title, FontId::proportional(14.0), Color32::WHITE);
    ui.painter().text(pos2(rect.left() + 4.0, rect.center().y + 9.5), Align2::LEFT_CENTER, desc, FontId::proportional(11.8), Color32::from_white_alpha(165));

    // Toggle track.
    let tc = t_raw.clamp(0.0, 1.0);
    let tr = track.height() * 0.5;
    let track_col = lerp_color(Color32::from_rgba_unmultiplied(142, 142, 147, 98), APPLE_GREEN, tc);
    ui.painter().rect_filled(track, tr, track_col);
    ui.painter().rect_stroke(track, tr, Stroke::new(0.8, Color32::from_white_alpha(48)), StrokeKind::Inside);

    // Thumb morphs from crisp white solid pill to hollow crystal lens when active/dragged!
    let active = spring_bool(ui.ctx(), resp_id.with("a"), dragging || down, 0.24, 0.58);
    let k = active.max(h * 0.45).clamp(0.0, 1.0);
    let stretch = 1.0 + (vel.abs() * 0.045).min(0.22);
    let size = vec2(knob_w * (1.0 + 0.34 * k) * stretch, 26.0 * (1.0 + 0.32 * k) / stretch.sqrt());
    let cx = (left_x + travel * t_raw).clamp(track.left() + knob_w * 0.3, track.right() - knob_w * 0.3);
    let thumb = Rect::from_center_size(pos2(cx, track.center().y), size);
    let kr = size.x.min(size.y) * 0.5;
    let inv = 1.0 - k;
    let fill_a = 0.14 + (0.98 - 0.14) * inv * inv;
    ui.painter().rect_filled(thumb.translate(vec2(0.0, 2.0)), kr, Color32::from_black_alpha(68));
    ui.painter().rect_filled(thumb, kr, Color32::from_rgba_unmultiplied(255, 255, 255, (fill_a * 255.0) as u8));
    ui.painter().rect_stroke(thumb, kr, Stroke::new(1.0, Color32::from_white_alpha(((0.25 + 0.55 * k) * 255.0) as u8)), StrokeKind::Inside);
}

fn spring_bool(ctx: &egui::Context, id: egui::Id, on: bool, response: f32, damping: f32) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
    ctx.data_mut(|d| {
        let st = d.get_temp_mut_or_insert_with(id, || SpringState::new(target));
        st.step(target, dt, response, damping)
    })
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

fn load_icon_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    let bytes = include_bytes!("../../../assets/icon/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("aeri-icon", color, egui::TextureOptions::LINEAR))
}

fn load_window_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../assets/icon/icon.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width: w, height: h })
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--silent") {
        let dir = args.iter().find_map(|a| a.strip_prefix("--dir=")).map(PathBuf::from);
        let code = installer::run_silent_install(dir);
        std::process::exit(code);
    }

    let start_page = match args.iter().find_map(|a| a.strip_prefix("--page=")) {
        Some("options") => Page::Options,
        Some("installing") => Page::Installing,
        Some("done") => Page::Done,
        _ => Page::Welcome,
    };

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Aeri Liquid Glass Setup")
        .with_inner_size([WIN_W, WIN_H])
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_maximize_button(false);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };

    let _ = Margin::same(0);
    eframe::run_native(
        "Aeri Liquid Glass Setup",
        options,
        Box::new(move |cc| Ok(Box::new(SetupApp::new(cc, start_page)))),
    )
}
