use super::{CURRENT, Check, Update, check, install};
use crate::theme;
use anyhow::Result;
use eframe::egui;
use porter::config::AppSettings;
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking,
    Message(&'static str),
    Available(Update),
    Downloading {
        count: Arc<AtomicU64>,
        total: u64,
    },
    Downloaded {
        dir: tempfile::TempDir,
        version: semver::Version,
    },
    Installing,
    Restart,
    Error(String),
}

#[derive(Default)]
pub struct Updater {
    state: State,
    task: Option<JoinHandle<Result<State>>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Updater {
    pub fn available(&self) -> bool {
        matches!(self.state, State::Available(_) | State::Downloaded { .. })
    }

    pub fn installing(&self) -> bool {
        matches!(self.state, State::Installing)
    }

    fn check(&mut self, settings: &mut AppSettings) {
        self.state = State::Checking;
        self.task = Some(thread::spawn(|| {
            Ok(match check()? {
                Check::Message(message) => State::Message(message),
                Check::Available(update) => State::Available(update),
            })
        }));
        if settings.check_for_updates {
            settings.last_update_check = Some(now());
        }
    }

    // Returns whether the app should quit for installation and whether settings changed.
    pub fn poll(&mut self, ctx: &egui::Context, settings: &mut AppSettings) -> (bool, bool) {
        if let Some(task) = &self.task {
            if !task.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(150));
                return (false, false);
            }
            self.state = match self.task.take().unwrap().join() {
                Ok(Ok(state)) => state,
                Ok(Err(err)) => State::Error(format!("{err:#}")),
                Err(_) => State::Error("Update task stopped unexpectedly.".to_owned()),
            };
            if matches!(self.state, State::Restart) {
                return (true, false);
            }
        }
        if settings.check_for_updates && !matches!(self.state, State::Downloaded { .. }) {
            let last = settings.last_update_check.unwrap_or(0);
            let current = now();
            if last > current || current - last >= 86_400 {
                self.check(settings);
                ctx.request_repaint();
                return (false, true);
            }
            ctx.request_repaint_after(Duration::from_secs(86_400 - (current - last)));
        }
        (false, false)
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        settings: &mut AppSettings,
        config: Option<&Path>,
        can_restart: bool,
    ) -> bool {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("Porter {CURRENT}"));
            if ui
                .add_enabled(self.task.is_none(), egui::Button::new("Check for updates"))
                .clicked()
            {
                self.check(settings);
                changed = settings.check_for_updates;
            }
        });
        if theme::checkbox(
            ui,
            !self.installing(),
            &mut settings.check_for_updates,
            "Check automatically every 24 hours",
        )
        .changed()
        {
            changed = true;
        }
        match &self.state {
            State::Idle | State::Restart => {}
            State::Checking => {
                ui.label("Checking for updates…");
            }
            State::Message(text) => {
                ui.label(*text);
            }
            State::Error(err) => {
                ui.colored_label(theme::palette(ui).error, err);
            }
            State::Available(update) => {
                let version = &update.version;
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Version {version} available"));
                    ui.hyperlink_to(
                        "Release notes",
                        format!("{}/releases/tag/{version}", env!("CARGO_PKG_REPOSITORY")),
                    );
                });
                if ui.add(theme::primary(ui, "Download update")).clicked()
                    && let State::Available(update) = std::mem::take(&mut self.state)
                {
                    let count = Arc::new(AtomicU64::default());
                    self.state = State::Downloading {
                        count: count.clone(),
                        total: update.archive.size,
                    };
                    self.task = Some(thread::spawn(move || {
                        let bytes = update.download(&count)?;
                        Ok(State::Downloaded {
                            dir: install::stage(&bytes)?,
                            version: update.version,
                        })
                    }));
                }
            }
            State::Downloaded { version, .. } => {
                ui.label(format!("Version {version} is ready to install."));
                if !can_restart {
                    ui.label("Stop all tunnels and finish your edits before restarting.");
                }
                if ui
                    .add_enabled(can_restart, theme::primary(ui, "Install and restart"))
                    .clicked()
                    && let State::Downloaded { dir, .. } =
                        std::mem::replace(&mut self.state, State::Installing)
                {
                    let config = config.map(Path::to_owned);
                    self.task = Some(thread::spawn(move || {
                        install::launch(dir, config.as_deref())?;
                        Ok(State::Restart)
                    }));
                }
            }
            State::Installing => {
                ui.label("Starting the update helper…");
            }
            State::Downloading { count, total } => {
                let done = count.load(Ordering::Relaxed);
                if done >= *total {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Preparing update…");
                    });
                } else {
                    ui.label(format!(
                        "Downloading {:.1} / {:.1} MB",
                        done as f64 / 1e6,
                        *total as f64 / 1e6
                    ));
                    ui.add(egui::ProgressBar::new(done as f32 / *total as f32));
                }
            }
        }
        changed
    }
}
