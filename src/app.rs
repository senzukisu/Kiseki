use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame,
    Layout, Margin, RichText, Sense, Stroke, StrokeKind, Ui, Vec2,
};

use crate::config::{Config, KeyPair, Lang, Method, Profile};
use crate::engine::{Engine, PairLive, Status};
use crate::i18n::{Tr, tr};
use crate::socd::SocdMode;
use crate::update::{self, Release, State, Updater};
use crate::{icon, keys, win};

// Colors loosely follow VALORANT's palette: dark navy and the signature red.
const BG: Color32 = Color32::from_rgb(0x0F, 0x19, 0x23);
const PANEL: Color32 = Color32::from_rgb(0x15, 0x22, 0x2E);
const CARD: Color32 = Color32::from_rgb(0x1B, 0x29, 0x36);
const CARD_HI: Color32 = Color32::from_rgb(0x23, 0x34, 0x44);
const LINE: Color32 = Color32::from_rgb(0x2C, 0x3D, 0x4E);
const TEXT: Color32 = Color32::from_rgb(0xEC, 0xE8, 0xE1);
const MUTED: Color32 = Color32::from_rgb(0x8B, 0x97, 0xA3);
const ACCENT: Color32 = Color32::from_rgb(icon::ACCENT[0], icon::ACCENT[1], icon::ACCENT[2]);
const ACCENT_DIM: Color32 = Color32::from_rgb(0x6E, 0x2A, 0x33);
const OK: Color32 = Color32::from_rgb(0x3C, 0xD6, 0x9A);
const WARN: Color32 = Color32::from_rgb(0xF2, 0xB8, 0x4B);

const REPO_URL: &str = "https://github.com/senzukisu/Kiseki";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Profiles,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureTarget {
    PairKey {
        profile: usize,
        pair: usize,
        side: usize,
    },
    Hotkey,
}

pub struct App {
    engine: Arc<Engine>,
    cfg: Config,
    tab: Tab,
    capture: Option<CaptureTarget>,
    confirm_remove: bool,
    running_apps: Vec<String>,
    elevated: bool,
    autostart: bool,
    notice: Option<(String, Instant)>,
    status: Status,
    updater: Updater,
    update_dismissed: bool,
    trim_pending: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_style(&cc.egui_ctx);

        let engine = crate::engine::get().clone();
        let ctx = cc.egui_ctx.clone();
        engine.set_repaint(move || ctx.request_repaint());

        let app = Self {
            cfg: engine.config(),
            engine,
            tab: Tab::Profiles,
            capture: None,
            confirm_remove: false,
            running_apps: Vec::new(),
            elevated: win::is_elevated(),
            autostart: win::autostart_enabled(),
            notice: None,
            status: Status::default(),
            updater: Updater::default(),
            update_dismissed: false,
            trim_pending: false,
        };
        if app.cfg.check_updates {
            app.check_updates(&cc.egui_ctx);
        }
        app
    }

    fn check_updates(&self, ctx: &egui::Context) {
        let ctx = ctx.clone();
        self.updater.check(move || ctx.request_repaint());
    }

    fn install_update(&self, ctx: &egui::Context, release: Release) {
        let ctx = ctx.clone();
        self.updater.install(
            release,
            move || ctx.request_repaint(),
            |res| {
                if res.is_ok() {
                    // The new version is already starting, get out of its way.
                    crate::quit();
                }
            },
        );
    }

    fn t(&self) -> &'static Tr {
        tr(self.cfg.lang)
    }

    fn notify(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    /// Pushes the UI copy of the config to the engine and to disk if it changed.
    fn commit(&mut self) {
        if self.cfg != self.engine.config() {
            self.engine.update_config(&self.cfg);
            if let Err(err) = self.cfg.save() {
                self.notify(format!("Can't save settings: {err}"));
            }
        }
    }

    fn start_capture(&mut self, target: CaptureTarget) {
        self.capture = Some(target);
        self.engine.begin_capture();
    }

    fn stop_capture(&mut self) {
        self.capture = None;
        self.engine.cancel_capture();
    }

    fn poll_capture(&mut self) {
        let Some(target) = self.capture else { return };
        if !self.engine.is_capturing() && self.engine.take_captured().is_none() {
            // Capture was cancelled somewhere else.
            self.capture = None;
            return;
        }
        let Some(vk) = self.engine.take_captured() else {
            return;
        };
        self.capture = None;
        if vk == keys::VK_ESCAPE {
            return;
        }
        match target {
            CaptureTarget::Hotkey => self.cfg.toggle_hotkey = Some(vk),
            CaptureTarget::PairKey {
                profile,
                pair,
                side,
            } => {
                let Some(p) = self.cfg.profiles.get_mut(profile) else {
                    return;
                };
                let used_elsewhere = p.pairs.iter().enumerate().any(|(i, kp)| {
                    let mine = if i == pair {
                        if side == 0 { kp.b } else { kp.a }
                    } else {
                        0
                    };
                    (i != pair && (kp.a == vk || kp.b == vk)) || mine == vk
                });
                if used_elsewhere {
                    let msg = self.t().key_in_use;
                    self.notify(msg);
                    return;
                }
                if let Some(kp) = p.pairs.get_mut(pair) {
                    if side == 0 { kp.a = vk } else { kp.b = vk }
                }
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.engine.take_show_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        if ctx.input(|i| i.viewport().close_requested()) && self.cfg.close_to_tray {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.stop_capture();
            self.trim_pending = true;
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        } else if self.trim_pending {
            // One frame later, once the window is actually gone.
            self.trim_pending = false;
            win::trim_memory();
        }

        // The hotkey and the tray can flip the master switch behind our back.
        let enabled = self.engine.enabled();
        if enabled != self.cfg.enabled {
            self.cfg.enabled = enabled;
        }
        self.status = self.engine.status();
        self.poll_capture();
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("header")
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(18, 12)),
            )
            .show(ui, |ui| self.header(ui));

        let update = self.updater.state();
        let show_update = match update {
            State::Available(_) => !self.update_dismissed,
            State::Downloading { .. } => true,
            _ => false,
        };
        if show_update {
            egui::Panel::top("update")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(0x14, 0x2E, 0x2A))
                        .inner_margin(Margin::symmetric(18, 8)),
                )
                .show(ui, |ui| self.update_banner(ui, update));
        }

        if !self.elevated {
            egui::Panel::top("admin")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(0x2E, 0x26, 0x17))
                        .inner_margin(Margin::symmetric(18, 8)),
                )
                .show(ui, |ui| self.admin_banner(ui));
        }

        if self.tab == Tab::Profiles {
            egui::Panel::left("profiles")
                .resizable(false)
                .exact_size(220.0)
                .frame(Frame::new().fill(PANEL).inner_margin(Margin::same(14)))
                .show(ui, |ui| self.profile_list(ui));
        }

        egui::CentralPanel::default_margins()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(18)))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| match self.tab {
                        Tab::Profiles => self.profile_editor(ui),
                        Tab::Settings => self.settings(ui),
                        Tab::About => self.about(ui),
                    });
            });

        self.show_notice(ui);
        self.commit();

        if self.capture.is_some() {
            // Keep the "press a key" text breathing.
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }
}

// ---------------------------------------------------------------------------
// Header, banner, notices

impl App {
    fn header(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
            paint_logo(ui, rect, self.cfg.enabled);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("Kiseki").size(22.0).strong().color(TEXT));
                ui.label(RichText::new(t.subtitle).size(12.0).color(MUTED));
            });

            ui.add_space(24.0);
            for (tab, label) in [
                (Tab::Profiles, t.tab_profiles),
                (Tab::Settings, t.tab_settings),
                (Tab::About, t.tab_about),
            ] {
                if tab_button(ui, label, self.tab == tab).clicked() {
                    self.tab = tab;
                    self.stop_capture();
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if master_switch(ui, self.cfg.enabled, t)
                    .on_hover_text(t.master_hint)
                    .clicked()
                {
                    self.cfg.enabled = !self.cfg.enabled;
                }
                ui.add_space(12.0);
                lang_switch(ui, &mut self.cfg.lang);
            });
        });

        ui.add_space(8.0);
        self.status_line(ui);
    }

    fn status_line(&self, ui: &mut Ui) {
        let t = self.t();
        let (dot, text) = if !self.cfg.enabled {
            (MUTED, t.status_disabled.to_string())
        } else if let Some(p) = self
            .status
            .active_profile
            .and_then(|i| self.cfg.profiles.get(i))
        {
            (OK, format!("{} {}", t.status_working, p.name))
        } else {
            (WARN, t.status_waiting.to_string())
        };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.5, dot);
            ui.label(RichText::new(text).color(TEXT));
            if let Some(exe) = &self.status.foreground_exe {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(exe).monospace().size(11.5).color(MUTED));
                    ui.label(
                        RichText::new(format!("{}:", t.status_foreground))
                            .size(11.5)
                            .color(MUTED),
                    );
                });
            }
        });
    }

    fn update_banner(&mut self, ui: &mut Ui, state: State) {
        let t = self.t();
        match state {
            State::Downloading { done, total } => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t.update_downloading).color(TEXT).size(12.5));
                    download_bar(ui, done, total, self.cfg.lang);
                });
            }
            State::Available(release) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("⬆").color(OK));
                    ui.label(
                        RichText::new(release_label(t, &release, self.cfg.lang))
                            .color(TEXT)
                            .size(12.5),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button(t.update_later).clicked() {
                            self.update_dismissed = true;
                        }
                        ui.hyperlink_to(t.update_notes, &release.html_url);
                        let install = egui::Button::new(
                            RichText::new(t.update_install).color(Color32::WHITE),
                        )
                        .fill(ACCENT);
                        if ui.add(install).clicked() {
                            self.install_update(ui.ctx(), release.clone());
                        }
                    });
                });
            }
            _ => {}
        }
    }

    fn admin_banner(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.horizontal(|ui| {
            ui.label(RichText::new("⚠").color(WARN));
            // Leave room for the button so long translations wrap instead of
            // sliding underneath it.
            let text_w = (ui.available_width() - 210.0).max(120.0);
            ui.allocate_ui(Vec2::new(text_w, 0.0), |ui| {
                ui.add(egui::Label::new(RichText::new(t.admin_warn).color(TEXT).size(12.5)).wrap());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(t.admin_btn).clicked() && win::relaunch_as_admin() {
                    crate::quit();
                }
            });
        });
    }

    fn show_notice(&mut self, ui: &mut Ui) {
        let Some((text, at)) = &self.notice else {
            return;
        };
        let age = at.elapsed();
        if age > Duration::from_secs(4) {
            self.notice = None;
            return;
        }
        egui::Area::new(egui::Id::unique("kiseki-notice"))
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -18.0])
            .show(ui.ctx(), |ui| {
                Frame::new()
                    .fill(CARD_HI)
                    .stroke(Stroke::new(1.0, WARN))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| ui.label(RichText::new(text.as_str()).color(TEXT)));
            });
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------
// Profiles

impl App {
    fn profile_list(&mut self, ui: &mut Ui) {
        let t = self.t();
        ui.label(RichText::new(t.profiles).size(11.0).strong().color(MUTED));
        ui.add_space(6.0);

        let mut select = None;
        for (i, p) in self.cfg.profiles.iter().enumerate() {
            let live = self.cfg.enabled && self.status.active_profile == Some(i);
            let selected = self.cfg.selected == i;
            if profile_entry(ui, p, selected, live).clicked() {
                select = Some(i);
            }
        }
        if let Some(i) = select {
            self.cfg.selected = i;
            self.confirm_remove = false;
            self.stop_capture();
        }

        ui.add_space(8.0);
        let mut new_profile = None;
        let menu = ui.menu_button(RichText::new(t.add_profile).color(ACCENT), |ui| {
            ui.set_min_width(220.0);
            if ui.button(t.add_valorant).clicked() {
                new_profile = Some(Profile::valorant());
            }
            ui.menu_button(t.add_running, |ui| {
                if self.running_apps.is_empty() {
                    ui.label(RichText::new(t.no_running).color(MUTED));
                }
                for exe in &self.running_apps {
                    if ui.button(exe).clicked() {
                        new_profile = Some(profile_for_exe(exe));
                    }
                }
            });
            if ui.button(t.add_browse).clicked()
                && let Some(exe) = pick_exe()
            {
                new_profile = Some(profile_for_exe(&exe));
            }
            if ui.button(t.add_empty).clicked() {
                new_profile = Some(Profile {
                    name: t.new_profile.into(),
                    ..Default::default()
                });
            }
        });
        if menu.response.clicked() {
            self.running_apps = win::running_apps();
        }
        if let Some(p) = new_profile {
            self.cfg.profiles.push(p);
            self.cfg.selected = self.cfg.profiles.len() - 1;
        }
    }

    fn profile_editor(&mut self, ui: &mut Ui) {
        let t = self.t();
        let idx = self.cfg.selected;
        if idx >= self.cfg.profiles.len() {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| ui.label(RichText::new(t.no_profiles).color(MUTED)));
            return;
        }
        let is_live = self.cfg.enabled && self.status.active_profile == Some(idx);

        // --- Target ---
        card(ui, |ui| {
            let p = &mut self.cfg.profiles[idx];
            field_label(ui, t.name);
            ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(f32::INFINITY));
            ui.add_space(8.0);

            field_label(ui, t.game);
            ui.horizontal(|ui| {
                let browse_w = 190.0;
                ui.add_enabled(
                    !p.any_window,
                    egui::TextEdit::singleline(&mut p.exe)
                        .hint_text(t.exe_hint)
                        .font(egui::TextStyle::Monospace)
                        .desired_width((ui.available_width() - browse_w).max(120.0)),
                );
                let menu = ui.add_enabled_ui(!p.any_window, |ui| {
                    ui.menu_button(t.running, |ui| {
                        if self.running_apps.is_empty() {
                            ui.label(RichText::new(t.no_running).color(MUTED));
                        }
                        for exe in &self.running_apps {
                            if ui.button(exe).clicked() {
                                p.exe = exe.clone();
                            }
                        }
                    })
                });
                if menu.inner.response.clicked() {
                    self.running_apps = win::running_apps();
                }
                if ui
                    .add_enabled(!p.any_window, egui::Button::new(t.browse))
                    .clicked()
                    && let Some(exe) = pick_exe()
                {
                    p.exe = exe;
                }
            });
            ui.add_space(4.0);
            ui.checkbox(&mut p.any_window, t.any_window)
                .on_hover_text(t.any_window_hint);
        });

        // --- Key pairs ---
        card(ui, |ui| {
            section_title(ui, t.pairs);
            ui.label(RichText::new(t.pairs_hint).size(12.0).color(MUTED));
            ui.add_space(8.0);

            let mut remove = None;
            let mut capture = None;
            let pairs = self.cfg.profiles[idx].pairs.clone();
            for (i, pair) in pairs.iter().enumerate() {
                let live = if is_live {
                    self.status.pairs.get(i).cloned()
                } else {
                    None
                };
                ui.horizontal(|ui| {
                    for side in 0..2 {
                        let vk = if side == 0 { pair.a } else { pair.b };
                        let target = CaptureTarget::PairKey {
                            profile: idx,
                            pair: i,
                            side,
                        };
                        let capturing = self.capture == Some(target);
                        if keycap(
                            ui,
                            vk,
                            capturing,
                            live.as_ref().map(|l| (l.held[side], l.sent[side])),
                            t,
                        )
                        .clicked()
                        {
                            capture = Some(target);
                        }
                        if side == 0 {
                            ui.label(RichText::new("⇄").size(20.0).color(MUTED));
                        }
                    }
                    ui.add_space(12.0);
                    if let Some(live) = &live {
                        live_legend(ui, live, t);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("✕").on_hover_text(t.remove).clicked() {
                            remove = Some(i);
                        }
                    });
                });
                ui.add_space(4.0);
            }
            if let Some(target) = capture {
                if self.capture == Some(target) {
                    self.stop_capture();
                } else {
                    self.start_capture(target);
                }
            }
            if let Some(i) = remove {
                self.stop_capture();
                self.cfg.profiles[idx].pairs.remove(i);
            }

            if self.capture.is_some() && matches!(self.capture, Some(CaptureTarget::PairKey { .. }))
            {
                ui.label(RichText::new(t.esc_cancel).size(11.5).color(MUTED));
            }

            ui.add_space(4.0);
            let mut add = None;
            ui.menu_button(RichText::new(t.add_pair).color(ACCENT), |ui| {
                let used: Vec<u16> = self.cfg.profiles[idx]
                    .pairs
                    .iter()
                    .flat_map(|p| [p.a, p.b])
                    .collect();
                for &(a, b) in keys::PRESETS {
                    let free = !used.contains(&a) && !used.contains(&b);
                    let label = format!("{}  ⇄  {}", keys::name(a), keys::name(b));
                    if ui.add_enabled(free, egui::Button::new(label)).clicked() {
                        add = Some((KeyPair { a, b }, false));
                    }
                }
                ui.separator();
                if ui.button(t.custom_pair).clicked() {
                    add = Some((KeyPair { a: 0, b: 0 }, true));
                }
            });
            if let Some((pair, custom)) = add {
                let pairs = &mut self.cfg.profiles[idx].pairs;
                pairs.push(pair);
                if custom {
                    let i = pairs.len() - 1;
                    self.start_capture(CaptureTarget::PairKey {
                        profile: idx,
                        pair: i,
                        side: 0,
                    });
                }
            }
        });

        // --- Method ---
        card(ui, |ui| {
            let p = &mut self.cfg.profiles[idx];
            section_title(ui, t.method);
            ui.columns(2, |cols| {
                choice_card(
                    &mut cols[0],
                    &mut p.method,
                    Method::Release,
                    t.method_release,
                    t.method_release_desc,
                );
                choice_card(
                    &mut cols[1],
                    &mut p.method,
                    Method::Hybrid,
                    t.method_hybrid,
                    t.method_hybrid_desc,
                );
            });
        });

        // --- SOCD mode ---
        card(ui, |ui| {
            let p = &mut self.cfg.profiles[idx];
            section_title(ui, t.mode);
            ui.columns(2, |cols| {
                choice_card(
                    &mut cols[0],
                    &mut p.mode,
                    SocdMode::LastWins,
                    t.mode_last,
                    t.mode_last_desc,
                );
                cols[1].add_enabled_ui(p.method == Method::Release, |ui| {
                    choice_card(
                        ui,
                        &mut p.mode,
                        SocdMode::Neutral,
                        t.mode_neutral,
                        t.mode_neutral_desc,
                    );
                });
            });
            if p.method == Method::Hybrid && p.mode == SocdMode::Neutral {
                ui.label(
                    RichText::new(t.neutral_needs_release)
                        .color(WARN)
                        .size(12.0),
                );
            }
        });

        // --- Danger zone ---
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if self.confirm_remove {
                ui.label(RichText::new(t.confirm_remove).color(TEXT));
                if ui
                    .add(
                        egui::Button::new(RichText::new(t.delete).color(Color32::WHITE))
                            .fill(ACCENT),
                    )
                    .clicked()
                {
                    self.cfg.profiles.remove(idx);
                    self.cfg.selected = idx.saturating_sub(1);
                    self.confirm_remove = false;
                    self.stop_capture();
                }
                if ui.button(t.cancel).clicked() {
                    self.confirm_remove = false;
                }
            } else if ui
                .add(egui::Button::new(RichText::new(t.remove_profile).color(ACCENT)).frame(false))
                .clicked()
            {
                self.confirm_remove = true;
            }
        });
    }
}

fn profile_for_exe(exe: &str) -> Profile {
    if exe.eq_ignore_ascii_case(crate::config::VALORANT_EXE) {
        return Profile::valorant();
    }
    let name = exe
        .strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe);
    Profile {
        name: name.to_string(),
        exe: exe.to_string(),
        ..Default::default()
    }
}

fn pick_exe() -> Option<String> {
    rfd::FileDialog::new()
        .add_filter("exe", &["exe"])
        .pick_file()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
}

// ---------------------------------------------------------------------------
// Settings & about

impl App {
    fn settings(&mut self, ui: &mut Ui) {
        let t = self.t();

        card(ui, |ui| {
            section_title(ui, t.language);
            lang_switch(ui, &mut self.cfg.lang);
        });

        card(ui, |ui| {
            section_title(ui, t.hotkey);
            ui.label(RichText::new(t.hotkey_hint).size(12.0).color(MUTED));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let capturing = self.capture == Some(CaptureTarget::Hotkey);
                let resp = match self.cfg.toggle_hotkey {
                    Some(vk) => keycap(ui, vk, capturing, None, t),
                    None if capturing => keycap(ui, 0, true, None, t),
                    None => ui.label(RichText::new(t.hotkey_none).color(MUTED)),
                };
                if resp.clicked() || ui.button(t.hotkey_change).clicked() {
                    if capturing {
                        self.stop_capture()
                    } else {
                        self.start_capture(CaptureTarget::Hotkey)
                    }
                }
                if self.cfg.toggle_hotkey.is_some() && ui.button(t.hotkey_clear).clicked() {
                    self.cfg.toggle_hotkey = None;
                    self.stop_capture();
                }
            });
            if self.cfg.toggle_hotkey.is_some() && !self.status.hotkey_ok {
                ui.label(RichText::new(t.hotkey_failed).color(WARN).size(12.0));
            }
        });

        card(ui, |ui| {
            if ui.checkbox(&mut self.autostart, t.autostart).changed()
                && !win::set_autostart(self.autostart)
            {
                self.autostart = win::autostart_enabled();
            }
            ui.checkbox(&mut self.cfg.start_minimized, t.start_minimized);
            ui.checkbox(&mut self.cfg.close_to_tray, t.close_to_tray);
        });

        card(ui, |ui| {
            section_title(ui, t.updates);
            ui.checkbox(&mut self.cfg.check_updates, t.update_auto);
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let busy = self.updater.is_busy();
                if ui
                    .add_enabled(!busy, egui::Button::new(t.update_check))
                    .clicked()
                {
                    self.update_dismissed = false;
                    self.check_updates(ui.ctx());
                }
                let (color, text) = match self.updater.state() {
                    State::Idle => (MUTED, format!("v{}", env!("CARGO_PKG_VERSION"))),
                    State::Checking => (MUTED, t.update_checking.to_string()),
                    State::UpToDate => (OK, t.update_latest.to_string()),
                    State::Available(r) => (OK, release_label(t, &r, self.cfg.lang)),
                    State::Downloading { .. } => (MUTED, t.update_downloading.to_string()),
                    State::Failed(e) => (WARN, format!("{}: {e}", t.update_failed)),
                };
                ui.label(RichText::new(text).color(color).size(12.5));
            });
            if let State::Downloading { done, total } = self.updater.state() {
                ui.add_space(4.0);
                download_bar(ui, done, total, self.cfg.lang);
            }
            if let State::Available(r) = self.updater.state() {
                ui.add_space(4.0);
                let install =
                    egui::Button::new(RichText::new(t.update_install).color(Color32::WHITE))
                        .fill(ACCENT);
                if ui.add(install).clicked() {
                    self.install_update(ui.ctx(), r);
                }
            }
        });

        card(ui, |ui| {
            section_title(ui, t.config_file);
            let path = Config::path();
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(path.display().to_string())
                        .monospace()
                        .size(11.5)
                        .color(MUTED),
                );
                if ui.button(t.open_folder).clicked()
                    && let Some(dir) = path.parent()
                {
                    let _ = std::fs::create_dir_all(dir);
                    win::open_folder(dir);
                }
            });
        });
    }

    fn about(&mut self, ui: &mut Ui) {
        let t = self.t();
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                paint_logo(ui, rect, true);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Kiseki").size(24.0).strong().color(TEXT));
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).color(MUTED));
                });
            });
            ui.add_space(10.0);
            ui.label(RichText::new(t.about_what).color(TEXT));
            ui.add_space(6.0);
            ui.label(RichText::new(t.about_how).color(TEXT));
            ui.add_space(10.0);
            ui.hyperlink_to("github.com/senzukisu/Kiseki", REPO_URL);
            ui.label(
                RichText::new("© 2026 Senzuki · Apache-2.0")
                    .size(11.5)
                    .color(MUTED),
            );
        });
        card(ui, |ui| {
            ui.label(RichText::new(t.about_risk).color(WARN).size(12.5));
        });
    }
}

// ---------------------------------------------------------------------------
// Widgets

fn setup_style(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    // Segoe UI looks native on Windows and has full Cyrillic. Fall back to
    // egui's built-in fonts if it's missing for some reason.
    for (name, file) in [("segoe", "segoeui.ttf"), ("segoe-symbol", "seguisym.ttf")] {
        let path =
            std::path::Path::new(&std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into()))
                .join("Fonts")
                .join(file);
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            let family = fonts.families.entry(FontFamily::Proportional).or_default();
            let at = if name == "segoe" { 0 } else { family.len() };
            family.insert(at, name.into());
        }
    }
    ctx.set_fonts(fonts);

    ctx.global_style_mut(|style| {
        style
            .text_styles
            .insert(egui::TextStyle::Body, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, FontId::proportional(14.0));
        style
            .text_styles
            .insert(egui::TextStyle::Monospace, FontId::monospace(13.0));
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 5.0);

        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.extreme_bg_color = Color32::from_rgb(0x0B, 0x13, 0x1B);
        v.override_text_color = None;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT_DIM;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.inactive.weak_bg_fill = CARD_HI;
        v.widgets.inactive.bg_fill = CARD_HI;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        v.widgets.hovered.weak_bg_fill = LINE;
        v.widgets.hovered.bg_fill = LINE;
        v.widgets.active.weak_bg_fill = ACCENT_DIM;
        v.widgets.active.bg_fill = ACCENT_DIM;
        for w in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
        ] {
            w.corner_radius = CornerRadius::same(6);
        }
    });
}

fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r = Frame::new()
        .fill(CARD)
        .corner_radius(10)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(12.0);
    r
}

fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(15.0).strong().color(TEXT));
    ui.add_space(2.0);
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(MUTED));
}

fn tab_button(ui: &mut Ui, label: &str, active: bool) -> egui::Response {
    let text = RichText::new(label)
        .size(14.0)
        .color(if active { TEXT } else { MUTED });
    let resp = ui.add(egui::Button::new(text).frame(false));
    if active {
        let r = resp.rect;
        ui.painter().line_segment(
            [
                r.left_bottom() + Vec2::new(4.0, 4.0),
                r.right_bottom() + Vec2::new(-4.0, 4.0),
            ],
            Stroke::new(2.0, ACCENT),
        );
    }
    resp
}

fn master_switch(ui: &mut Ui, on: bool, t: &Tr) -> egui::Response {
    let size = Vec2::new(132.0, 36.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let anim = ui.ctx().animate_bool(resp.id, on);
    let fill = lerp_color(CARD_HI, ACCENT, anim);
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(18), fill);
    if resp.hovered() {
        p.rect_stroke(
            rect,
            CornerRadius::same(18),
            Stroke::new(1.0, TEXT),
            StrokeKind::Inside,
        );
    }
    let knob_x = egui::lerp(rect.left() + 18.0..=rect.right() - 18.0, anim);
    p.circle_filled(egui::pos2(knob_x, rect.center().y), 13.0, Color32::WHITE);
    let label = if on { t.master_on } else { t.master_off };
    let text_x = egui::lerp(rect.center().x + 10.0..=rect.center().x - 10.0, anim);
    p.text(
        egui::pos2(text_x, rect.center().y),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        if on { Color32::WHITE } else { MUTED },
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn lang_switch(ui: &mut Ui, lang: &mut Lang) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        // Right-to-left layouts reverse the order, keep EN first visually.
        let order = if ui.layout().main_dir() == egui::Direction::RightToLeft {
            [(Lang::Ru, "RU"), (Lang::En, "EN")]
        } else {
            [(Lang::En, "EN"), (Lang::Ru, "RU")]
        };
        for (l, label) in order {
            ui.selectable_value(lang, l, RichText::new(label).size(12.5));
        }
    });
}

fn profile_entry(ui: &mut Ui, p: &Profile, selected: bool, live: bool) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 48.0), Sense::click());
    let painter = ui.painter();
    let fill = if selected {
        CARD_HI
    } else if resp.hovered() {
        CARD
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    if selected {
        let bar = egui::Rect::from_min_size(
            rect.min + Vec2::new(0.0, 10.0),
            Vec2::new(3.0, rect.height() - 20.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), ACCENT);
    }
    let name = if p.name.trim().is_empty() {
        "—"
    } else {
        p.name.as_str()
    };
    let sub = if p.any_window { "*" } else { p.exe.as_str() };
    painter.text(
        rect.left_top() + Vec2::new(14.0, 8.0),
        egui::Align2::LEFT_TOP,
        name,
        FontId::proportional(14.5),
        TEXT,
    );
    painter.text(
        rect.left_top() + Vec2::new(14.0, 28.0),
        egui::Align2::LEFT_TOP,
        ellipsize(sub, 26),
        FontId::proportional(11.0),
        MUTED,
    );
    if live {
        painter.circle_filled(rect.right_center() - Vec2::new(14.0, 0.0), 4.5, OK);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A keyboard key. `live` is `(held, sent)` when the profile is active.
fn keycap(
    ui: &mut Ui,
    vk: u16,
    capturing: bool,
    live: Option<(bool, bool)>,
    t: &Tr,
) -> egui::Response {
    let label = if capturing {
        t.press_key.to_string()
    } else if vk == 0 {
        "?".into()
    } else {
        keys::name(vk)
    };
    let font = FontId::proportional(if capturing { 12.5 } else { 16.0 });
    let text_w = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), TEXT).size().x);
    let size = Vec2::new((text_w + 28.0).max(56.0), 44.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());

    let (held, sent) = live.unwrap_or((false, false));
    let fill = if sent {
        ACCENT
    } else if held {
        ACCENT_DIM
    } else if resp.hovered() {
        LINE
    } else {
        CARD_HI
    };
    let stroke = if capturing {
        let pulse = (ui.input(|i| i.time) * 4.0).sin() as f32 * 0.5 + 0.5;
        Stroke::new(2.0, lerp_color(ACCENT_DIM, ACCENT, pulse))
    } else {
        Stroke::new(1.0, LINE)
    };
    let p = ui.painter();
    // Little "depth" under the key so it reads as a keycap.
    p.rect_filled(
        rect.translate(Vec2::new(0.0, 3.0)),
        CornerRadius::same(8),
        Color32::from_black_alpha(90),
    );
    p.rect_filled(rect, CornerRadius::same(8), fill);
    p.rect_stroke(rect, CornerRadius::same(8), stroke, StrokeKind::Inside);
    let color = if capturing {
        MUTED
    } else if sent {
        Color32::WHITE
    } else {
        TEXT
    };
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        color,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn live_legend(ui: &mut Ui, live: &PairLive, t: &Tr) {
    let any = live.held.iter().any(|h| *h);
    let color = if any { TEXT } else { MUTED };
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            dot(ui, ACCENT_DIM);
            ui.label(RichText::new(t.legend_held).size(11.0).color(color));
        });
        ui.horizontal(|ui| {
            dot(ui, ACCENT);
            ui.label(RichText::new(t.legend_sent).size(11.0).color(color));
        });
    });
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn choice_card<T: PartialEq + Copy>(
    ui: &mut Ui,
    value: &mut T,
    option: T,
    title: &str,
    desc: &str,
) {
    let selected = *value == option;
    let enabled = ui.is_enabled();
    let frame = Frame::new()
        .fill(if selected { CARD_HI } else { BG })
        .stroke(Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { ACCENT } else { LINE },
        ))
        .corner_radius(8)
        .inner_margin(Margin::same(12));
    let resp = frame
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(86.0);
            // ui.columns() hands us a justified layout, and egui then justifies
            // wrapped labels too, which stretches the spaces between words.
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    let p = ui.painter();
                    p.circle_stroke(
                        rect.center(),
                        6.5,
                        Stroke::new(1.5, if selected { ACCENT } else { MUTED }),
                    );
                    if selected {
                        p.circle_filled(rect.center(), 3.5, ACCENT);
                    }
                    ui.label(RichText::new(title).strong().color(TEXT));
                });
                ui.label(RichText::new(desc).size(12.0).color(MUTED));
            });
        })
        .response;
    let resp = ui.interact(resp.rect, resp.id.with("click"), Sense::click());
    if enabled && resp.clicked() {
        *value = option;
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
}

fn paint_logo(ui: &mut Ui, rect: egui::Rect, active: bool) {
    let p = ui.painter();
    let color = if active { ACCENT } else { CARD_HI };
    p.rect_filled(rect, CornerRadius::same((rect.width() * 0.22) as u8), color);
    let s = rect.width();
    let arrow = |cy: f32, right: bool| {
        let y = rect.top() + s * cy;
        let (x0, x1) = (rect.left() + s * 0.22, rect.left() + s * 0.78);
        let (from, to) = if right { (x0, x1) } else { (x1, x0) };
        let dir = if right { 1.0 } else { -1.0 };
        let stroke = Stroke::new(s * 0.08, Color32::WHITE);
        p.line_segment(
            [egui::pos2(from, y), egui::pos2(to - dir * s * 0.04, y)],
            stroke,
        );
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(to, y),
                egui::pos2(to - dir * s * 0.2, y - s * 0.12),
                egui::pos2(to - dir * s * 0.2, y + s * 0.12),
            ],
            Color32::WHITE,
            Stroke::NONE,
        ));
    };
    arrow(0.37, true);
    arrow(0.63, false);
}

/// "New version available: 0.2.0 (5.3 MB)"
fn release_label(t: &Tr, release: &Release, lang: Lang) -> String {
    let mut s = format!("{} {}", t.update_available, release.version());
    if let Some(size) = release.download_size() {
        s += &format!(" ({})", update::format_size(size, lang == Lang::Ru));
    }
    s
}

fn download_bar(ui: &mut Ui, done: u64, total: u64, lang: Lang) {
    let ru = lang == Lang::Ru;
    let (fraction, text) = if total > 0 {
        let f = (done as f32 / total as f32).clamp(0.0, 1.0);
        let text = format!(
            "{} / {} · {:.0}%",
            update::format_size(done, ru),
            update::format_size(total, ru),
            f * 100.0
        );
        (f, text)
    } else {
        (0.0, update::format_size(done, ru))
    };
    ui.add(
        egui::ProgressBar::new(fraction)
            .desired_width(ui.available_width().min(360.0))
            .fill(ACCENT)
            .text(RichText::new(text).size(12.0).color(Color32::WHITE))
            .animate(total == 0),
    );
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}
