//! egui window + tray icon. Dark, rounded look: a start screen with the QR code
//! until a phone connects, then the live screen (video, floating controls, cards).

use crate::conn::{lock, Approval, Shared, State};
use crate::settings::{Backend, Filter, Settings};
use crate::{autostart, vcam};
use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, Frame, Layout, Rect, RichText, Sense, Stroke,
    StrokeKind, UiBuilder, Vec2, ViewportCommand,
};
use protocol::Control;
use std::sync::{mpsc, Arc};
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

const BG: Color32 = Color32::from_rgb(0x12, 0x13, 0x1a);
const PANEL: Color32 = Color32::from_rgb(0x1b, 0x1c, 0x26);
const SOFT: Color32 = Color32::from_rgb(0x23, 0x25, 0x34);
const RAISED: Color32 = Color32::from_rgb(0x2b, 0x2d, 0x3d);
const HOVER: Color32 = Color32::from_rgb(0x36, 0x39, 0x4d);
const LINE: Color32 = Color32::from_rgb(0x22, 0x24, 0x2f);
const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf3, 0xf7);
const MUTED: Color32 = Color32::from_rgb(0xa9, 0xad, 0xc1);
const PURPLE: Color32 = Color32::from_rgb(0x8b, 0x6c, 0xff);
const GREEN: Color32 = Color32::from_rgb(0x3d, 0xdc, 0x97);
const YELLOW: Color32 = Color32::from_rgb(0xff, 0xc9, 0x3c);
const PINK: Color32 = Color32::from_rgb(0xff, 0x8c, 0xc4);
const BLUE: Color32 = Color32::from_rgb(0x6a, 0xb8, 0xff);
const DANGER: Color32 = Color32::from_rgb(0xff, 0x9d, 0xb0);
const DANGER_BG: Color32 = Color32::from_rgb(0x3a, 0x1d, 0x26);
const ON_LIGHT: Color32 = Color32::from_rgb(0x1c, 0x16, 0x40);

pub const CREDIT: &str = "Made by Abdulkareem";
pub const LINKEDIN: &str = "https://www.linkedin.com/in/abdulkareem-alsaou/";

/// "Made by Abdulkareem", opening his LinkedIn profile.
fn credit(ui: &mut egui::Ui, text: RichText) {
    ui.hyperlink_to(text, LINKEDIN)
        .on_hover_text("Abdulkareem on LinkedIn");
}

enum TrayMsg {
    Show,
    Quit,
}

pub struct App {
    shared: Arc<Shared>,
    texture: Option<egui::TextureHandle>,
    shown_seq: Option<u64>,
    rgba: Vec<u8>,
    _tray: Option<TrayIcon>,
    tray_rx: mpsc::Receiver<TrayMsg>,
    quitting: bool,
    // Local control state mirrored to the phone (flashlight and zoom live in State,
    // because the hotkeys change them too).
    ev: i8,
    mic: bool,
    audio_devices: Vec<String>,
    /// Start screen QR: internet link (remote.rs) instead of the Wi-Fi one.
    internet: bool,
    /// Device of the approval prompt we already flashed the taskbar for.
    asked: Option<String>,
    show_settings: bool,
}

/// The app icon (phone on a monitor, white on purple), drawn at any size.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    // Rounded rectangle test in the 112x112 design space.
    let inside = |u: f32, v: f32, (x0, y0, x1, y1): (f32, f32, f32, f32), r: f32| {
        let dx = (x0 + r - u).max(u - (x1 - r)).max(0.0);
        let dy = (y0 + r - v).max(v - (y1 - r)).max(0.0);
        u >= x0 && u <= x1 && v >= y0 && v <= y1 && dx * dx + dy * dy <= r * r
    };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (u, v) = (
                (x as f32 + 0.5) * 112.0 / size as f32,
                (y as f32 + 0.5) * 112.0 / size as f32,
            );
            let monitor = inside(u, v, (11.5, 41.5, 100.5, 94.5), 12.0)
                && !inside(u, v, (20.5, 50.5, 91.5, 85.5), 4.0);
            let phone = inside(u, v, (40.0, 12.0, 72.0, 52.0), 8.0)
                && (u - 56.0).powi(2) + (v - 27.0).powi(2) > 64.0;
            let px = if monitor || phone {
                [255, 255, 255, 255]
            } else if inside(u, v, (0.0, 0.0, 112.0, 112.0), 30.0) {
                [0x8b, 0x6c, 0xff, 255]
            } else {
                [0, 0, 0, 0]
            };
            out.extend_from_slice(&px);
        }
    }
    out
}

fn theme(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = PANEL;
    v.window_corner_radius = CornerRadius::same(20);
    v.window_stroke = Stroke::NONE;
    v.selection.bg_fill = PURPLE;
    v.override_text_color = Some(TEXT);
    let w = &mut v.widgets;
    for s in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        s.corner_radius = CornerRadius::same(10);
    }
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    (
        w.inactive.bg_fill,
        w.inactive.weak_bg_fill,
        w.inactive.bg_stroke,
    ) = (HOVER, RAISED, Stroke::NONE); // bg_fill = checkbox/radio boxes: lighter so they show on cards
    (
        w.hovered.bg_fill,
        w.hovered.weak_bg_fill,
        w.hovered.bg_stroke,
    ) = (Color32::from_rgb(0x48, 0x4c, 0x66), HOVER, Stroke::NONE);
    (w.active.bg_fill, w.active.weak_bg_fill, w.active.bg_stroke) = (PURPLE, PURPLE, Stroke::NONE);
    ctx.set_visuals_of(egui::Theme::Dark, v);
    ctx.all_styles_mut(|s| {
        use egui::{FontId, TextStyle};
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(14.0, 8.0);
        s.spacing.interact_size.y = 32.0;
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(15.0));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles
            .insert(TextStyle::Heading, FontId::proportional(30.0));
    });
}

fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t).color(MUTED)
}

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::new()
        .fill(PANEL)
        .corner_radius(20)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// Opens the Windows picture picker on its own thread and makes the choice the background.
fn choose_picture(sh: Arc<Shared>) {
    std::thread::spawn(move || {
        if let Some(path) = crate::pick::picture() {
            let note = sh.set_background_image(&path).err();
            lock(&sh.state).bg_note = note;
            sh.repaint();
        }
    });
}

/// A grid of small pill buttons, three to a row, one of them selected. True when it changed.
fn chips<'a, T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: impl IntoIterator<Item = (T, &'a str)>,
) -> bool {
    let mut changed = false;
    let w = ((ui.available_width() - 2.0 * 6.0) / 3.0).floor() - 1.0; // rounding must not wrap a row
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.horizontal_wrapped(|ui| {
            for (v, name) in options {
                let on = *value == v;
                let text = RichText::new(name).small().strong().color(if on {
                    Color32::WHITE
                } else {
                    MUTED
                });
                let b = egui::Button::new(text)
                    .fill(if on { PURPLE } else { RAISED })
                    .corner_radius(9)
                    .min_size(vec2(w, 30.0));
                if ui.add(b).clicked() && !on {
                    *value = v;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// A row of pill buttons, one of them selected. Returns true when it changed.
fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
    on_fill: Color32,
) -> bool {
    let mut changed = false;
    Frame::new()
        .fill(BG)
        .corner_radius(12)
        .inner_margin(4)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let n = options.len() as f32;
            let w = (ui.available_width() - 4.0 * (n - 1.0)) / n;
            ui.horizontal(|ui| {
                for &(v, label) in options {
                    let on = *value == v;
                    let text = RichText::new(label).strong().color(if on {
                        Color32::WHITE
                    } else {
                        MUTED
                    });
                    let b = egui::Button::new(text)
                        .fill(if on { on_fill } else { Color32::TRANSPARENT })
                        .corner_radius(9)
                        .min_size(vec2(w, 34.0));
                    if ui.add(b).clicked() && !on {
                        *value = v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn logo(ui: &mut egui::Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let s = size / 112.0;
    let at = |x: f32, y: f32| r.min + vec2(x * s, y * s);
    let p = ui.painter();
    p.rect_filled(r, 30.0 * s, PURPLE);
    p.rect_stroke(
        Rect::from_min_max(at(16.0, 46.0), at(96.0, 90.0)),
        8.0 * s,
        Stroke::new(9.0 * s, Color32::WHITE),
        StrokeKind::Middle,
    );
    p.rect_filled(
        Rect::from_min_max(at(40.0, 12.0), at(72.0, 52.0)),
        8.0 * s,
        Color32::WHITE,
    );
    p.circle_filled(at(56.0, 27.0), 8.0 * s, PURPLE);
}

fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32, dot: Color32) {
    Frame::new()
        .fill(bg)
        .corner_radius(99)
        .inner_margin(egui::Margin::symmetric(12, 5))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, dot);
            ui.label(RichText::new(text).strong().size(13.0).color(fg));
        });
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shared: Arc<Shared>) -> App {
        *lock(&shared.repaint) = Some(cc.egui_ctx.clone());
        theme(&cc.egui_ctx);
        let (tx, tray_rx) = mpsc::channel();
        let tray = build_tray(&cc.egui_ctx, tx);
        App {
            shared,
            texture: None,
            shown_seq: None,
            rgba: Vec::new(),
            _tray: tray,
            tray_rx,
            quitting: false,
            internet: false,
            asked: None,
            show_settings: false,
            ev: 0,
            mic: true,
            audio_devices: crate::audio::render_devices(),
        }
    }

    fn update_texture(&mut self, ctx: &egui::Context) {
        let frame = lock(&self.shared.preview).clone();
        let Some((seq, f)) = frame else { return };
        if self.shown_seq == Some(seq) {
            return;
        }
        self.shown_seq = Some(seq);
        let small = if f.width > 960 {
            f.scaled(f.width / 2, f.height / 2)
        } else {
            (*f).clone()
        };
        small.to_rgba(&mut self.rgba);
        let img = egui::ColorImage::from_rgba_unmultiplied([small.width, small.height], &self.rgba);
        match &mut self.texture {
            Some(t) => t.set(img, egui::TextureOptions::LINEAR),
            None => {
                self.texture = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR))
            }
        }
    }

    // ------------------------------------------------------------------ bars

    fn top_bar(&mut self, ui: &mut egui::Ui, st: &State) {
        ui.horizontal_centered(|ui| {
            logo(ui, 32.0);
            ui.label(RichText::new("FreeCam").size(18.0).strong());
            if st.connected.is_some() && st.paused {
                pill(
                    ui,
                    "PAUSED",
                    YELLOW,
                    Color32::from_rgb(0x3a, 0x2f, 0x10),
                    YELLOW,
                );
            } else if st.connected.is_some() {
                pill(
                    ui,
                    "LIVE",
                    Color32::from_rgb(0x6f, 0xf0, 0xb4),
                    Color32::from_rgb(0x15, 0x30, 0x1f),
                    GREEN,
                );
            }
            ui.label(muted(&st.status));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(40.0, 36.0), Sense::hover());
                let fill = if self.show_settings { PURPLE } else { RAISED };
                let gear = icon_button(ui, r, Icon::Sliders, Color32::WHITE, fill, Sense::click());
                if gear.on_hover_text("Settings").clicked() {
                    self.show_settings = !self.show_settings;
                }
                if !st.enabled {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Connect").strong())
                                .fill(PURPLE)
                                .corner_radius(12),
                        )
                        .clicked()
                    {
                        lock(&self.shared.state).enabled = true;
                    }
                } else if st.connected.is_some() {
                    let b = egui::Button::new(RichText::new("Disconnect").strong().color(DANGER))
                        .fill(DANGER_BG)
                        .corner_radius(12);
                    if ui.add(b).clicked() {
                        lock(&self.shared.state).enabled = false;
                        self.shared.drop_session();
                    }
                    // Privacy pause: apps see "Be right back"; the phone stays connected.
                    let (text, fg, fill) = if st.paused {
                        ("Resume camera", Color32::from_rgb(0x3a, 0x2a, 0x00), YELLOW)
                    } else {
                        ("Pause camera", TEXT, RAISED)
                    };
                    let b = egui::Button::new(RichText::new(text).strong().color(fg))
                        .fill(fill)
                        .corner_radius(12);
                    if ui.add(b).on_hover_text("Ctrl+Alt+P").clicked() {
                        self.shared.toggle_pause();
                    }
                }
                self.update_button(ui);
            });
        });
    }

    /// "Update to x.y.z"; hidden unless a newer release exists.
    fn update_button(&self, ui: &mut egui::Ui) {
        use crate::update::{self, Status};
        // Clone first: install() locks `update` again.
        let status = lock(&self.shared.update).clone();
        let (version, url, error) = match status {
            Status::Idle => return,
            Status::Downloading => {
                ui.label(RichText::new("Updating… FreeCam will restart").color(GREEN));
                return;
            }
            Status::Available { version, url } => (version, url, None),
            Status::Failed {
                version,
                url,
                error,
            } => (version, url, Some(error)),
        };
        let b = egui::Button::new(
            RichText::new(format!("Update to {version}"))
                .strong()
                .color(Color32::WHITE),
        )
        .fill(PURPLE)
        .corner_radius(12);
        let mut r = ui.add(b);
        if let Some(e) = error {
            r = r.on_hover_text(format!("Last try failed: {e}"));
        }
        if r.clicked() {
            update::install(self.shared.clone(), version, url);
        }
    }

    // ------------------------------------------------------------ start screen

    fn start_screen(&mut self, ui: &mut egui::Ui, st: &State) {
        let area = ui.max_rect();
        let size = vec2(
            880f32.min(area.width() - 16.0),
            440f32.min(area.height() - 8.0),
        );
        let rect = Rect::from_center_size(area.center(), size);
        let token = lock(&self.shared.settings).web_token.clone();
        let url = if self.internet {
            format!("{}#{token}", crate::remote::PAGE)
        } else {
            st.web_url.clone()
        };
        let p = ui.painter().clone();
        p.rect_filled(rect, 28.0, PANEL);
        // Left: the QR code on purple.
        let left = Rect::from_min_size(rect.min, vec2(320.0, size.y));
        p.rect_filled(
            left,
            CornerRadius {
                nw: 28,
                sw: 28,
                ne: 0,
                se: 0,
            },
            PURPLE,
        );
        let tile = Rect::from_center_size(left.center() - vec2(0.0, 34.0), Vec2::splat(252.0));
        p.rect_filled(tile, 18.0, Color32::WHITE);
        if url.is_empty() {
            p.text(
                tile.center(),
                egui::Align2::CENTER_CENTER,
                "No network",
                egui::FontId::proportional(16.0),
                ON_LIGHT,
            );
        } else {
            qr(&p, tile.shrink(10.0), &url);
        }
        p.text(
            pos2(left.center().x, tile.max.y + 24.0),
            egui::Align2::CENTER_CENTER,
            "Scan with your phone's camera",
            egui::FontId::proportional(16.0),
            Color32::WHITE,
        );
        if !url.is_empty() {
            let r =
                Rect::from_center_size(pos2(left.center().x, tile.max.y + 62.0), vec2(100.0, 30.0));
            let copy = egui::Button::new(RichText::new("Copy link").small().color(Color32::WHITE))
                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 40))
                .corner_radius(8);
            if ui.put(r, copy).clicked() {
                ui.ctx().copy_text(url.clone());
            }
        }
        // Right: what to do, and the Wi-Fi / internet switch.
        let right = Rect::from_min_max(
            pos2(left.max.x + 32.0, rect.min.y + 30.0),
            rect.max - vec2(32.0, 26.0),
        );
        ui.scope_builder(UiBuilder::new().max_rect(right), |ui| {
            ui.label(RichText::new("Your phone is\nthe webcam.").size(34.0).strong());
            ui.label(muted(
                "Nothing to install on the phone. Scan the code, allow the camera, and FreeCam shows up in Zoom, Discord, Meet and OBS.",
            ));
            ui.add_space(4.0);
            segmented(ui, &mut self.internet, &[(false, "Same Wi-Fi"), (true, "Anywhere (internet)")], RAISED);
            self.start_status(ui, st);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let n = lock(&self.shared.settings).allowed_phones.len();
                    let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                    icon(ui.painter(), r, Icon::Shield, GREEN);
                    ui.label(muted(format!(
                        "{n} phone{} allowed · new phones must be approved here",
                        if n == 1 { "" } else { "s" }
                    )));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let b = egui::Button::new(RichText::new("New link").strong())
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0, HOVER))
                            .corner_radius(10);
                        let r = ui.add(b).on_hover_text(
                            "Makes a new QR code. Old links stop working and every phone has to be allowed again.",
                        );
                        if r.clicked() {
                            if let Err(e) = crate::web::new_link(&self.shared) {
                                lock(&self.shared.state).web_error = Some(e.to_string());
                            }
                        }
                    });
                });
            });
        });
    }

    fn start_status(&mut self, ui: &mut egui::Ui, st: &State) {
        let (problem, text, hint) = if self.internet {
            match (&st.remote_error, st.remote_ready) {
                (Some(e), _) => (true, e.clone(), ""),
                (None, false) => (false, "Connecting to the internet servers…".to_string(), ""),
                (None, true) => (
                    false,
                    "Waiting for a phone…".to_string(),
                    "Wi-Fi or mobile data",
                ),
            }
        } else {
            match (&st.web_error, st.web_url.is_empty()) {
                (Some(e), _) => (true, e.clone(), ""),
                (None, true) => (true, "This PC has no network connection.".to_string(), ""),
                (None, false) => (
                    false,
                    "Waiting for a phone…".to_string(),
                    "First time: tap Advanced › Proceed",
                ),
            }
        };
        Frame::new()
            .fill(SOFT)
            .corner_radius(14)
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if problem {
                        ui.label(RichText::new(text).color(Color32::from_rgb(0xff, 0xb3, 0x8a)));
                        if ui.link("Check connection").clicked() {
                            crate::doctor::spawn(self.shared.clone());
                            self.show_settings = true;
                        }
                    } else {
                        for c in [PURPLE, PINK, YELLOW] {
                            let (r, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.5, c);
                        }
                        ui.label(RichText::new(text).strong());
                        if !hint.is_empty() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(muted(hint).small());
                            });
                        }
                    }
                });
            });
    }

    // ------------------------------------------------------------- live screen

    fn live_screen(&mut self, ui: &mut egui::Ui, st: &State) {
        let full = ui.max_rect();
        let side_w = 290.0;
        let video = Rect::from_min_max(full.min, pos2(full.max.x - side_w - 18.0, full.max.y));
        let side = Rect::from_min_max(pos2(full.max.x - side_w, full.min.y), full.max);
        self.video(ui, video, st);
        ui.scope_builder(UiBuilder::new().max_rect(side), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.side_cards(ui, st));
        });
    }

    fn video(&mut self, ui: &mut egui::Ui, rect: Rect, st: &State) {
        let p = ui.painter().clone();
        p.rect_filled(rect, 24.0, Color32::from_rgb(0x2b, 0x2a, 0x44));
        match &self.texture {
            Some(tex) => {
                let ts = tex.size_vec2();
                let scale = (rect.width() / ts.x).min(rect.height() / ts.y);
                let img_rect = Rect::from_center_size(rect.center(), ts * scale);
                let img = egui::Image::new((tex.id(), ts * scale))
                    .corner_radius(24)
                    .sense(Sense::click());
                let resp = ui.put(img_rect, img);
                if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.clicked()) {
                    self.focus_at(resp.rect, pos);
                    p.circle_stroke(pos, 20.0, (2.0, YELLOW));
                }
            }
            None => {
                p.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Waiting for video…",
                    egui::FontId::proportional(16.0),
                    MUTED,
                );
            }
        }
        p.rect_stroke(rect, 24.0, Stroke::new(2.0, PURPLE), StrokeKind::Inside);

        // Quality chip, top left.
        let lat = if st.latency_ms > 0.0 {
            format!(" · {:.0} ms", st.latency_ms)
        } else {
            String::new()
        };
        let kbps = st.stats.as_ref().map_or(String::new(), |s| {
            format!(" · {:.1} Mbps", s.bitrate_kbps as f32 / 1000.0)
        });
        let chip = format!(
            "{}x{} · {:.0} fps{kbps}{lat}",
            st.video_size.0, st.video_size.1, st.fps
        );
        let galley = p.layout_no_wrap(chip, egui::FontId::proportional(13.0), TEXT);
        let chip_rect = Rect::from_min_size(
            rect.min + vec2(14.0, 14.0),
            galley.size() + vec2(24.0, 12.0),
        );
        p.rect_filled(
            chip_rect,
            10.0,
            Color32::from_rgba_unmultiplied(18, 19, 26, 205),
        );
        p.galley(chip_rect.min + vec2(12.0, 6.0), galley, TEXT);

        // Floating controls, bottom centre.
        let s = lock(&self.shared.settings).clone();
        let has_torch = st.stats.as_ref().is_none_or(|s| s.has_torch);
        let buttons: [(Icon, &str, bool, Color32); 5] = [
            (Icon::Switch, "Switch camera", false, RAISED),
            (
                Icon::Bolt,
                "Flashlight (on the front camera the phone screen lights up instead) · Ctrl+Alt+L",
                st.torch,
                YELLOW,
            ),
            (
                Icon::Phone,
                "Vertical video (apps see a tall camera; reopen the camera in your app)",
                s.portrait,
                PURPLE,
            ),
            (Icon::Mirror, "Mirror video", s.mirror, PURPLE),
            (
                Icon::Rotate,
                "Rotate 180° (fix upside-down)",
                s.rotate180,
                PURPLE,
            ),
        ];
        let (bw, gap, pad) = (52.0, 10.0, 10.0);
        let dock = Rect::from_center_size(
            pos2(rect.center().x, rect.max.y - 16.0 - (bw + 2.0 * pad) / 2.0),
            vec2(5.0 * bw + 4.0 * gap + 2.0 * pad, bw + 2.0 * pad),
        );
        p.rect_filled(dock, 22.0, Color32::from_rgba_unmultiplied(18, 19, 26, 225));
        for (i, (which, tip, on, on_fill)) in buttons.into_iter().enumerate() {
            let r = Rect::from_min_size(
                dock.min + vec2(pad + i as f32 * (bw + gap), pad),
                Vec2::splat(bw),
            );
            let fg = if on && on_fill == YELLOW {
                Color32::from_rgb(0x3a, 0x2a, 0x00)
            } else {
                Color32::WHITE
            };
            let enabled = i != 1 || has_torch;
            let fill = if on { on_fill } else { RAISED };
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let fg = if enabled { fg } else { MUTED };
            let resp = icon_button(ui, r, which, fg, fill, sense);
            let resp = resp.on_hover_text(if enabled {
                tip
            } else {
                "This phone has no flashlight"
            });
            if !resp.clicked() {
                continue;
            }
            match i {
                0 => self.shared.send(Control::SwitchCamera),
                1 => self.shared.toggle_torch(),
                2 => self.apply(Settings {
                    portrait: !s.portrait,
                    ..s.clone()
                }),
                3 => self.apply(Settings {
                    mirror: !s.mirror,
                    ..s.clone()
                }),
                _ => self.apply(Settings {
                    rotate180: !s.rotate180,
                    ..s.clone()
                }),
            }
        }
    }

    fn side_cards(&mut self, ui: &mut egui::Ui, st: &State) {
        let sh = self.shared.clone();
        let dropped = ui
            .ctx()
            .input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            let note = sh.set_background_image(&path).err();
            lock(&sh.state).bg_note = note;
        }
        let stats = st.stats.clone();
        let (ev_min, ev_max, zmax) = stats
            .as_ref()
            .map_or((-6, 6, 4.0), |s| (s.ev_min, s.ev_max, s.zoom_max.max(1.0)));
        ui.spacing_mut().slider_width = 258.0;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Brightness").strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("{:+}", self.ev)).strong().color(PINK));
                });
            });
            if ui
                .add(egui::Slider::new(&mut self.ev, ev_min..=ev_max).show_value(false))
                .changed()
            {
                sh.send(Control::Exposure(self.ev));
            }
        });
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Zoom").strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{:.1}×", st.zoom))
                            .strong()
                            .color(BLUE),
                    );
                });
            });
            let mut zoom = st.zoom;
            let mut changed = ui
                .add(egui::Slider::new(&mut zoom, 1.0..=zmax).show_value(false))
                .changed();
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 20.0) / 3.0;
                for z in [1.0f32, 2.0, 3.0] {
                    let b = egui::Button::new(RichText::new(format!("{z:.0}×")).strong())
                        .min_size(vec2(w, 32.0));
                    let tip = format!("Ctrl+Alt+{z:.0}");
                    if ui.add_enabled(z <= zmax, b).on_hover_text(tip).clicked() {
                        zoom = z;
                        changed = true;
                    }
                }
            });
            if changed {
                sh.set_zoom(zoom);
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("Quality").strong());
            let (mut res, mut fps) = {
                let s = lock(&sh.settings);
                (s.resolution, s.fps)
            };
            if segmented(
                ui,
                &mut res,
                &[(480u16, "480p"), (720, "720p"), (1080, "1080p")],
                PURPLE,
            ) {
                sh.send(Control::Resolution(res));
                self.save(|s| s.resolution = res);
            }
            if segmented(ui, &mut fps, &[(30u8, "30 fps"), (60, "60 fps")], PURPLE) {
                sh.send(Control::Fps(fps));
                self.save(|s| s.fps = fps);
            }
            // The phone page steps down on its own when it can't keep up (auto quality).
            let short = st.video_size.0.min(st.video_size.1);
            let lower_fps = st.video_fps > 0 && st.video_fps < fps;
            if st.browser.is_some() && short > 0 && (short < res as usize || lower_fps) {
                ui.label(
                    RichText::new(format!(
                        "The phone lowered this to {short}p {} fps to keep up.",
                        st.video_fps
                    ))
                    .small()
                    .color(YELLOW),
                );
                if ui.button(format!("Try {res}p {fps} fps again")).clicked() {
                    sh.send(Control::Resolution(res));
                    sh.send(Control::Fps(fps));
                }
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("Effects").strong());
            let s = lock(&sh.settings).clone();
            let browser = st.browser.is_some();
            ui.add_enabled_ui(browser, |ui| {
                let mut framing = s.framing;
                let f = ui
                    .checkbox(&mut framing, "Auto-framing")
                    .on_hover_text("Keeps your face centred and zooms in a little as you move");
                ui.label(muted("Background (Ctrl+Alt+B blurs)").small());
                let mut bg = s.background as usize;
                let names = crate::settings::BACKGROUNDS.iter().copied().enumerate();
                let custom = crate::settings::CUSTOM_BG as usize;
                let have_picture = crate::settings::background_path().is_some_and(|p| p.exists());
                let picked = chips(ui, &mut bg, names);
                if picked && bg == custom && !have_picture {
                    choose_picture(sh.clone()); // nothing saved yet: ask for one first
                } else if picked || f.changed() {
                    self.save(|s| (s.background, s.framing) = (bg as u8, framing));
                    sh.send_effects();
                }
                ui.horizontal(|ui| {
                    if ui
                        .button("Choose picture…")
                        .on_hover_text("Or drop a picture onto this window")
                        .clicked()
                    {
                        choose_picture(sh.clone());
                    }
                    if let Some(note) = &st.bg_note {
                        ui.label(RichText::new(note).small().color(YELLOW));
                    }
                });
            });
            if !browser {
                ui.label(
                    muted("Backgrounds and auto-framing work with the phone browser.").small(),
                );
            }
            ui.label(muted("Filter").small());
            let mut filter = s.filter;
            chips(ui, &mut filter, Filter::ALL);
            if filter != s.filter {
                self.save(|s| s.filter = filter);
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("Presets").strong());
            ui.label(
                muted("Save the zoom, filter, background, framing and mirror; switch with Ctrl+Alt+F1–F3.")
                    .small(),
            );
            let presets = lock(&sh.settings).presets.clone();
            for n in 1..=3u8 {
                let p = presets.get(&n.to_string());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width() - 150.0); // room for Use + Save
                        ui.label(RichText::new(format!("Preset {n}")).strong());
                        let what = p.map_or("Empty".to_string(), |p| {
                            let filter = Filter::ALL
                                .iter()
                                .find(|f| f.0 == p.filter)
                                .map_or("", |f| f.1);
                            let mut parts = vec![format!("{:.1}×", p.zoom), filter.to_string()];
                            if let Some(bg) = crate::settings::BACKGROUNDS
                                .get(p.background as usize)
                                .filter(|_| p.background > 0)
                            {
                                parts.push(bg.to_lowercase());
                            }
                            if p.framing {
                                parts.push("framing".into());
                            }
                            if p.mirror {
                                parts.push("mirror".into());
                            }
                            parts.join(" · ")
                        });
                        ui.label(muted(what).small());
                    });
                    let use_b = egui::Button::new(RichText::new("Use").strong())
                        .fill(PURPLE)
                        .min_size(vec2(60.0, 30.0));
                    if ui
                        .add_enabled(p.is_some(), use_b)
                        .on_hover_text(format!("Ctrl+Alt+F{n}"))
                        .clicked()
                    {
                        sh.use_preset(n);
                    }
                    let save_b = egui::Button::new(RichText::new("Save").strong())
                        .min_size(vec2(60.0, 30.0));
                    if ui
                        .add(save_b)
                        .on_hover_text("Save the current look here")
                        .clicked()
                    {
                        sh.save_preset(n);
                    }
                });
            }
        });
        card(ui, |ui| {
            if ui.checkbox(&mut self.mic, "Phone microphone").changed() {
                sh.send(Control::Mic(self.mic));
            }
            // Level meter: shows the phone is actually sending sound.
            let live = st
                .mic_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(500));
            let level = if live {
                st.mic_level.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), Sense::hover());
            ui.painter().rect_filled(r, 4.0, RAISED);
            let mut fill = r;
            fill.set_width(r.width() * level.sqrt()); // sqrt: quiet speech still shows
            let colour = if level > 0.9 { PINK } else { GREEN };
            ui.painter().rect_filled(fill, 4.0, colour);
            if live {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            } else if self.mic {
                ui.label(muted("No sound from the phone yet.").small());
            }
            if st.browser.is_some() {
                let mut ns = lock(&sh.settings).noise_suppression;
                if ui
                    .checkbox(&mut ns, "Noise suppression")
                    .on_hover_text("The phone's browser filters out fans, typing and street noise")
                    .changed()
                {
                    self.save(|s| s.noise_suppression = ns);
                    sh.send(Control::NoiseSuppression(ns));
                }
            }
            let to = lock(&sh.settings).audio_device.clone();
            ui.label(
                muted(if to.is_empty() {
                    "Choose where the phone's sound goes in Settings › Phone audio to (for example CABLE Input from VB-CABLE).".to_string()
                } else {
                    format!("Plays into {to}; pick its output as the microphone in your call app.")
                })
                .small(),
            );
            if st.browser.is_none() {
                // Only the phone app can focus on a tapped spot.
                ui.label(muted("Click the video to focus.").small());
            }
        });
        card(ui, |ui| {
            ui.label(muted("Pick ").small());
            ui.label(RichText::new("FreeCam Phone Camera").strong());
            ui.label(muted("as the camera in Zoom, Discord, Meet or OBS.").small());
        });
    }

    fn focus_at(&self, r: Rect, pos: egui::Pos2) {
        let (mut x, mut y) = (
            (pos.x - r.left()) / r.width(),
            (pos.y - r.top()) / r.height(),
        );
        // Undo the display transforms to get back to the phone's image space.
        let s = lock(&self.shared.settings).clone();
        if s.mirror {
            x = 1.0 - x;
        }
        let front = lock(&self.shared.state)
            .stats
            .as_ref()
            .is_some_and(|s| s.facing == 1);
        if front != s.rotate180 {
            x = 1.0 - x;
            y = 1.0 - y;
        }
        self.shared.send(Control::Focus { x, y });
    }

    // ---------------------------------------------------------------- settings

    fn settings_panel(&mut self, ui: &mut egui::Ui, st: &State) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Settings").size(20.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                let close = icon_button(ui, r, Icon::Close, Color32::WHITE, RAISED, Sense::click());
                if close.on_hover_text("Close").clicked() {
                    self.show_settings = false;
                }
            });
        });
        let mut s = lock(&self.shared.settings).clone();
        card(ui, |ui| {
            ui.label(RichText::new("Phone app (Wi-Fi / USB)").strong());
            ui.radio_value(&mut s.device, String::new(), "Automatic (USB preferred)");
            for serial in &st.usb {
                ui.radio_value(
                    &mut s.device,
                    format!("usb:{serial}"),
                    format!("USB: {serial}"),
                );
            }
            for name in st.wifi.keys() {
                ui.radio_value(
                    &mut s.device,
                    format!("wifi:{name}"),
                    format!("Wi-Fi: {name}"),
                );
            }
            if st.usb.is_empty() && st.wifi.is_empty() {
                ui.label(
                    muted("No phone app found. The browser QR code works without it.").small(),
                );
            }
            ui.horizontal(|ui| {
                ui.label(muted("adb path").small());
                ui.text_edit_singleline(&mut s.adb_path)
                    .on_hover_text("Leave empty to auto-detect");
            });
        });
        card(ui, |ui| {
            ui.label(RichText::new("Video").strong());
            ui.checkbox(&mut s.mirror, "Mirror video");
            ui.checkbox(&mut s.rotate180, "Rotate 180° (fix upside-down)");
            ui.checkbox(&mut s.portrait, "Vertical camera (portrait)")
                .on_hover_text(
                "Apps see a 1080x1920 camera. Reopen the camera in your app after changing this.",
            );
        });
        card(ui, |ui| {
            ui.label(RichText::new("Windows").strong());
            ui.checkbox(&mut s.start_with_windows, "Start with Windows");
            egui::ComboBox::from_label("Virtual camera")
                .selected_text(format!("{:?}", s.backend))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.backend, Backend::Auto, "Auto");
                    ui.selectable_value(
                        &mut s.backend,
                        Backend::MediaFoundation,
                        "Media Foundation (Win 11)",
                    );
                    ui.selectable_value(&mut s.backend, Backend::DirectShow, "DirectShow");
                    ui.selectable_value(&mut s.backend, Backend::Both, "Both");
                });
            ui.label(muted(lock(&self.shared.outputs).status.clone()).small());
            egui::ComboBox::from_label("Phone audio to")
                .selected_text(if s.audio_device.is_empty() {
                    "Off".to_string()
                } else {
                    s.audio_device.clone()
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.audio_device, String::new(), "Off");
                    for d in &self.audio_devices {
                        ui.selectable_value(&mut s.audio_device, d.clone(), d);
                    }
                });
        });
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Connection doctor").strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if st.doctor_running {
                        "Checking…"
                    } else {
                        "Check"
                    };
                    if ui
                        .add_enabled(!st.doctor_running, egui::Button::new(label))
                        .clicked()
                    {
                        crate::doctor::spawn(self.shared.clone());
                    }
                });
            });
            match &st.doctor {
                None => {
                    ui.label(muted("Phone can't connect? This checks the network, firewall, internet servers, camera and microphone.").small());
                }
                Some(checks) => {
                    for c in checks {
                        ui.horizontal_top(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
                            let colour = if c.ok { GREEN } else { YELLOW };
                            ui.painter().circle_filled(r.center(), 4.5, colour);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(c.title).strong());
                                ui.label(muted(&c.detail).small());
                            });
                        });
                    }
                }
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("Shortcuts (work in any app)").strong());
            for (key, _, what) in crate::hotkey::KEYS {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Ctrl+Alt+{key}"))
                            .monospace()
                            .color(PURPLE),
                    );
                    ui.label(muted(*what).small());
                });
            }
        });
        card(ui, |ui| {
            ui.label(RichText::new("About").strong());
            ui.label(format!("FreeCam {}", crate::update::VERSION));
            credit(
                ui,
                RichText::new(CREDIT).color(Color32::from_rgb(0xb9, 0xa8, 0xff)),
            );
        });
        self.apply(s);
    }

    /// Saves changed settings and applies what needs more than a save.
    fn apply(&mut self, s: Settings) {
        let old = lock(&self.shared.settings).clone();
        if format!("{s:?}") == format!("{old:?}") {
            return;
        }
        if s.device != old.device {
            self.shared.drop_session();
        }
        if s.backend != old.backend || s.portrait != old.portrait {
            // Drop the old outputs first so their names/devices are released.
            *lock(&self.shared.outputs) = vcam::Outputs::none();
            *lock(&self.shared.outputs) = vcam::Outputs::new(s.backend, s.portrait);
        }
        if s.audio_device != old.audio_device {
            *lock(&self.shared.audio) = crate::audio::Sink::new(&s.audio_device);
        }
        if s.start_with_windows != old.start_with_windows {
            autostart::set(s.start_with_windows);
        }
        *lock(&self.shared.settings) = s.clone();
        s.save();
    }

    fn save(&self, f: impl FnOnce(&mut Settings)) {
        let mut s = lock(&self.shared.settings);
        f(&mut s);
        s.save();
    }

    // ------------------------------------------------------------ allow prompt

    /// "Allow this phone?" for a phone browser that hasn't been allowed yet (web::approve).
    fn approval_prompt(&mut self, ctx: &egui::Context, a: &Approval) {
        if self.asked.as_deref() != Some(a.device.as_str()) {
            self.asked = Some(a.device.clone());
            // Bring the window back from the tray or the taskbar so the question is seen.
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Critical,
            ));
        }
        // The page labels itself "Android phone · Chrome (1ffd)"; the code is shown big.
        let (name, code) = match a.label.rfind(" (") {
            Some(i) if a.label.ends_with(')') => (
                &a.label[..i],
                a.label[i + 2..a.label.len() - 1].to_uppercase(),
            ),
            _ => (a.label.as_str(), String::new()),
        };
        let mut answer = None;
        egui::Modal::new(egui::Id::unique("allow-phone"))
            .frame(Frame::new().fill(PANEL).corner_radius(28).inner_margin(32))
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                    ui.painter()
                        .rect_filled(r, 22.0, Color32::from_rgb(0x2a, 0x23, 0x50));
                    let lilac = Color32::from_rgb(0xb9, 0xa8, 0xff);
                    icon(ui.painter(), r.shrink(18.0), Icon::Phone, lilac);
                    ui.label(RichText::new("Allow this phone?").size(26.0).strong());
                    ui.label(muted(format!("{name} wants to be this PC's camera.")));
                    if !code.is_empty() {
                        Frame::new()
                            .fill(BG)
                            .corner_radius(16)
                            .inner_margin(egui::Margin::symmetric(22, 12))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new(&code)
                                            .monospace()
                                            .size(32.0)
                                            .strong()
                                            .color(YELLOW),
                                    );
                                    ui.label(muted("Same code on your phone's screen?").small());
                                });
                            });
                    }
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 10.0) / 2.0;
                        let deny = egui::Button::new(RichText::new("Deny").strong())
                            .min_size(vec2(w, 48.0))
                            .corner_radius(14);
                        if ui.add(deny).clicked() {
                            answer = Some(false);
                        }
                        let allow = egui::Button::new(
                            RichText::new("Allow")
                                .strong()
                                .color(Color32::from_rgb(0x0b, 0x2a, 0x1c)),
                        )
                        .fill(GREEN)
                        .min_size(vec2(w, 48.0))
                        .corner_radius(14);
                        if ui.add(allow).clicked() {
                            answer = Some(true);
                        }
                    });
                    ui.label(muted("Only allow phones you own. Asked once per phone.").small());
                });
            });
        if let Some(ok) = answer {
            if let Some(p) = lock(&self.shared.state).approval.as_mut() {
                p.answer = Some(ok);
            }
        }
    }
}

/// Paints `text` as a QR code into `rect` (on white, 2-module quiet zone).
fn qr(p: &egui::Painter, rect: Rect, text: &str) {
    let Ok(code) = qrcode::QrCode::new(text) else {
        return;
    };
    let n = code.width();
    let total = n + 4;
    let px = (rect.width() / total as f32).floor().max(2.0);
    let origin = rect.center() - Vec2::splat(px * total as f32 / 2.0);
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let at = origin + vec2((i % n + 2) as f32, (i / n + 2) as f32) * px;
            p.rect_filled(Rect::from_min_size(at, Vec2::splat(px)), 0.0, ON_LIGHT);
        }
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Switch,
    Bolt,
    Phone,
    Mirror,
    Rotate,
    Sliders,
    Shield,
    Close,
}

/// Line icons drawn in a 24x24 grid scaled to `r` (the app font has no symbols).
fn icon(p: &egui::Painter, r: Rect, which: Icon, c: Color32) {
    let k = r.width() / 24.0;
    let at = |x: f32, y: f32| r.min + vec2(x, y) * k;
    let st = Stroke::new(2.0 * k.max(0.75), c);
    let line = |pts: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            pts.iter().map(|&(x, y)| at(x, y)).collect(),
            st,
        ));
    };
    let arc = |cx: f32, cy: f32, rad: f32, a0: f32, a1: f32| -> Vec<egui::Pos2> {
        (0..=16)
            .map(|i| {
                let a = (a0 + (a1 - a0) * i as f32 / 16.0).to_radians();
                at(cx + rad * a.cos(), cy + rad * a.sin())
            })
            .collect()
    };
    match which {
        Icon::Switch => {
            p.add(egui::Shape::line(arc(12.0, 12.0, 8.0, 200.0, 340.0), st));
            p.add(egui::Shape::line(arc(12.0, 12.0, 8.0, 20.0, 160.0), st));
            line(&[(17.0, 5.5), (19.5, 9.3), (15.5, 10.0)]);
            line(&[(7.0, 18.5), (4.5, 14.7), (8.5, 14.0)]);
        }
        Icon::Bolt => line(&[
            (13.0, 2.0),
            (5.0, 14.0),
            (11.0, 14.0),
            (10.0, 22.0),
            (18.0, 10.0),
            (12.0, 10.0),
            (13.0, 2.0),
        ]),
        Icon::Phone => {
            p.rect_stroke(
                Rect::from_min_max(at(7.0, 2.0), at(17.0, 22.0)),
                3.0 * k,
                st,
                StrokeKind::Middle,
            );
            line(&[(10.5, 18.5), (13.5, 18.5)]);
        }
        Icon::Mirror => {
            line(&[(12.0, 3.0), (12.0, 21.0)]);
            line(&[(9.0, 7.0), (4.0, 17.0), (9.0, 17.0), (9.0, 7.0)]);
            line(&[(15.0, 7.0), (20.0, 17.0), (15.0, 17.0), (15.0, 7.0)]);
        }
        Icon::Rotate => {
            p.add(egui::Shape::line(arc(12.0, 12.0, 8.0, -60.0, 250.0), st));
            line(&[(19.5, 3.5), (16.0, 5.1), (19.0, 8.5)]);
        }
        Icon::Sliders => {
            for (y, x) in [(6.0, 15.0), (12.0, 9.0), (18.0, 16.0)] {
                line(&[(4.0, y), (20.0, y)]);
                p.circle_filled(at(x, y), 2.6 * k, c);
            }
        }
        Icon::Shield => {
            line(&[
                (12.0, 3.0),
                (19.0, 6.0),
                (19.0, 12.0),
                (12.0, 21.0),
                (5.0, 12.0),
                (5.0, 6.0),
                (12.0, 3.0),
            ]);
            line(&[(9.0, 12.0), (11.0, 14.0), (15.0, 10.0)]);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
    }
}

/// A button with a painted icon in it.
fn icon_button(
    ui: &mut egui::Ui,
    r: Rect,
    which: Icon,
    fg: Color32,
    fill: Color32,
    sense: Sense,
) -> egui::Response {
    let resp = ui.put(
        r,
        egui::Button::new("")
            .fill(fill)
            .corner_radius(14)
            .sense(sense),
    );
    let s = r.width().min(r.height()) * 0.46;
    icon(
        ui.painter(),
        Rect::from_center_size(r.center(), Vec2::splat(s)),
        which,
        fg,
    );
    resp
}

fn build_tray(ctx: &egui::Context, tx: mpsc::Sender<TrayMsg>) -> Option<TrayIcon> {
    let menu = Menu::new();
    let show = MenuItem::new("Show FreeCam", true, None);
    let quit = MenuItem::new("Quit", true, None);
    menu.append(&show).ok()?;
    menu.append(&quit).ok()?;
    let (show_id, quit_id) = (show.id().clone(), quit.id().clone());
    let (c1, t1) = (ctx.clone(), tx.clone());
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let msg = if e.id == quit_id {
            TrayMsg::Quit
        } else if e.id == show_id {
            TrayMsg::Show
        } else {
            return;
        };
        let _ = t1.send(msg);
        c1.request_repaint();
    }));
    let c2 = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::DoubleClick { .. } = e {
            let _ = tx.send(TrayMsg::Show);
            c2.request_repaint();
        }
    }));
    let icon = tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).ok()?;
    TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("FreeCam")
        .with_icon(icon)
        .build()
        .ok()
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(m) = self.tray_rx.try_recv() {
            match m {
                TrayMsg::Show => {
                    ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
                TrayMsg::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        // Closing the window hides it to the tray; Quit from the tray exits.
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self._tray.is_some() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.update_texture(&ctx);
        let st = lock(&self.shared.state).clone();
        egui::Panel::top("top")
            .exact_size(60.0)
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(20, 0))
                    .stroke(Stroke::new(1.0, LINE)),
            )
            .show(ui, |ui| self.top_bar(ui, &st));
        egui::Panel::bottom("credit")
            .exact_size(30.0)
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(egui::Margin::symmetric(20, 0)),
            )
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    credit(
                        ui,
                        RichText::new(CREDIT)
                            .small()
                            .color(Color32::from_rgb(0xb9, 0xa8, 0xff)),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(muted(format!("Version {}", crate::update::VERSION)).small());
                    });
                });
            });
        if self.show_settings {
            egui::Panel::right("settings")
                .resizable(false)
                .exact_size(340.0)
                .frame(
                    Frame::new()
                        .fill(BG)
                        .inner_margin(16)
                        .stroke(Stroke::new(1.0, LINE)),
                )
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.settings_panel(ui, &st));
                });
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(18))
            .show(ui, |ui| {
                if st.connected.is_some() {
                    self.live_screen(ui, &st);
                } else {
                    self.start_screen(ui, &st);
                }
            });
        match &st.approval {
            Some(a) => self.approval_prompt(&ctx, a),
            None => self.asked = None,
        }
    }
}
