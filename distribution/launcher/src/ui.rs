//! egui drawing of the `Screen`s and the glue between the window, the state machine and the
//! worker. All logic lives in `app::next`; this file only draws and forwards events.

use crate::app::{Command, Event, Screen, next};
use crate::messages;
use eframe::egui;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

pub const WINDOW_SIZE: [f32; 2] = [420.0, 220.0];

pub fn native_options() -> eframe::NativeOptions {
    #[cfg(target_os = "macos")]
    let png = include_bytes!("../icons/kubache-tester-macos.png");
    #[cfg(not(target_os = "macos"))]
    let png = include_bytes!("../icons/kubache-tester-64.png");
    let icon = eframe::icon_data::from_png_bytes(png).expect("valid Kubache launcher icon");
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(icon)
            .with_title(messages::WINDOW_TITLE)
            .with_inner_size(WINDOW_SIZE)
            .with_resizable(false)
            .with_maximize_button(false),
        ..Default::default()
    }
}

pub struct LauncherApp {
    screen: Screen,
    events: Receiver<Event>,
    commands: Sender<Command>,
    key_input: String,
    /// The window is closing for real (not an intercepted close request).
    exiting: bool,
}

impl LauncherApp {
    pub fn new(screen: Screen, events: Receiver<Event>, commands: Sender<Command>) -> Self {
        LauncherApp { screen, events, commands, key_input: String::new(), exiting: false }
    }

    fn dispatch(&mut self, ctx: &egui::Context, event: Event) {
        let (screen, commands) = next(&self.screen, event);
        self.screen = screen;
        for cmd in commands {
            match cmd {
                Command::Exit => {
                    self.exiting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                other => {
                    let _ = self.commands.send(other);
                }
            }
        }
    }
}

impl eframe::App for LauncherApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        loop {
            match self.events.try_recv() {
                Ok(ev) => self.dispatch(ctx, ev),
                Err(TryRecvError::Empty) => break,
                // Every sender is gone: the worker thread died (a panic). Say so instead of
                // waiting forever.
                Err(TryRecvError::Disconnected) => {
                    self.dispatch(ctx, Event::WorkerGone);
                    break;
                }
            }
        }
        if matches!(self.screen, Screen::Working { .. }) {
            // A dying worker cannot request a repaint: look again now and then.
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        if !self.exiting && ctx.input(|i| i.viewport().close_requested()) {
            match self.screen {
                Screen::Playing { .. } | Screen::ConfirmClose { .. } => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.dispatch(ctx, Event::CloseRequested);
                }
                // Anywhere else the window just closes.
                _ => {}
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut click: Option<Event> = None;
        egui::CentralPanel::default_margins().show(ui, |ui| {
            click = draw(ui, &self.screen, &mut self.key_input);
        });
        if let Some(ev) = click {
            if matches!(ev, Event::KeySubmitted(_)) {
                self.key_input.clear();
            }
            self.dispatch(&ctx, ev);
        }
    }
}

fn error_text(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).color(egui::Color32::from_rgb(230, 100, 100)));
}

fn header(ui: &mut egui::Ui, nick: &str, build: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(nick).strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(messages::build_label(build)).weak());
        });
    });
    ui.add_space(8.0);
}

/// Draws one screen and returns the event the user caused, if any.
fn draw(ui: &mut egui::Ui, screen: &Screen, key_input: &mut String) -> Option<Event> {
    let mut out = None;
    match screen {
        Screen::NeedKey { error } => {
            ui.label(messages::ENTER_KEY);
            let edit = ui.add(
                egui::TextEdit::singleline(key_input)
                    .desired_width(f32::INFINITY)
                    .hint_text("kb1-…"),
            );
            // Ctrl+V / Cmd+V come from eframe's "clipboard" feature; this menu is for the mouse.
            edit.context_menu(|ui| {
                if ui.button(messages::PASTE).clicked() {
                    edit.request_focus();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    ui.close();
                }
            });
            if let Some(e) = error {
                error_text(ui, e);
            }
            ui.add_space(8.0);
            let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(messages::LOGIN).clicked() || submit {
                out = Some(Event::KeySubmitted(key_input.clone()));
            }
        }
        Screen::Working { status, progress } => {
            ui.add_space(24.0);
            ui.label(status);
            ui.add_space(8.0);
            if let Some((done, total)) = progress
                && *total > 0
            {
                let frac = (*done as f64 / *total as f64).clamp(0.0, 1.0) as f32;
                ui.add(egui::ProgressBar::new(frac).show_percentage());
            } else {
                ui.add(egui::Spinner::new());
            }
        }
        Screen::Ready { nick, build, notice, .. } => {
            header(ui, nick, build);
            if let Some(n) = notice {
                ui.label(n);
            }
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                let play = egui::Button::new(egui::RichText::new(messages::PLAY).size(20.0))
                    .min_size(egui::vec2(160.0, 44.0));
                if ui.add(play).clicked() {
                    out = Some(Event::PlayClicked);
                }
            });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.horizontal(|ui| {
                    if ui.link(messages::CHANGE_KEY).clicked() {
                        out = Some(Event::ChangeKey);
                    }
                    ui.add_space(12.0);
                    if ui.link(messages::CHECK_FILES).clicked() {
                        out = Some(Event::Repair);
                    }
                });
            });
        }
        Screen::Playing { nick, build, notice, .. } => {
            header(ui, nick, build);
            ui.label(messages::PLAYING);
            if let Some(n) = notice {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(n).color(egui::Color32::from_rgb(230, 190, 90)));
            }
        }
        Screen::ConfirmClose { .. } => {
            ui.add_space(24.0);
            ui.label(messages::CONFIRM_CLOSE);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if ui.button(messages::CLOSE).clicked() {
                    out = Some(Event::CloseConfirmed);
                }
                if ui.button(messages::CANCEL).clicked() {
                    out = Some(Event::CloseCancelled);
                }
            });
        }
        Screen::Error { text, can_change_key, can_repair, can_retry } => {
            ui.add_space(12.0);
            error_text(ui, text);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if *can_retry && ui.button(messages::RETRY).clicked() {
                    out = Some(Event::Retry);
                }
                if *can_change_key && ui.button(messages::CHANGE_KEY).clicked() {
                    out = Some(Event::ChangeKey);
                }
                if *can_repair && ui.button(messages::CHECK_FILES).clicked() {
                    out = Some(Event::Repair);
                }
            });
        }
    }
    out
}

/// A tiny window with one line of text (second instance, startup failure).
struct MessageApp(String);

impl eframe::App for MessageApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.add_space(20.0);
            ui.label(&self.0);
        });
    }
}

pub fn show_message(text: &str) {
    let text = text.to_string();
    let mut opts = native_options();
    opts.viewport = opts.viewport.with_inner_size([300.0, 90.0]);
    let _ = eframe::run_native(
        messages::WINDOW_TITLE,
        opts,
        Box::new(move |_cc| Ok(Box::new(MessageApp(text)))),
    );
}

#[test]
fn launcher_window_has_a_transparent_icon() {
    let icon = native_options().viewport.icon.expect("launcher window icon");
    assert_eq!(icon.width, icon.height);
    assert!(icon.width >= 64);
    assert_eq!(icon.rgba[3], 0);
    assert!(icon.rgba.chunks_exact(4).any(|pixel| pixel[3] == 255));
}
