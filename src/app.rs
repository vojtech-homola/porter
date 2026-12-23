use porter::platform::activation::{SingleInstanceGuard, SingleInstanceSignalPump};
mod dialogs;
use crate::{
    theme,
    tray::{TrayCommand, TrayController},
    ui::{self, Action, PresetEditor, RemoteEditor},
    update,
};
use eframe::egui;
use porter::{
    auth::{PromptKind, Secret},
    config::*,
    platform::autostart,
    preset,
    ssh_config::{DiscoveryWorker, SshHostEntry},
    storage::{LoadOutcome, PersistenceState, StorageWorker, StoreCommand, StoreEvent},
    tunnel::*,
};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
pub struct PorterApp {
    config: Option<AppConfig>,
    storage: StorageWorker,
    discovery: DiscoveryWorker,
    entries: Vec<SshHostEntry>,
    supervisor: TunnelSupervisor,
    instance: SingleInstanceSignalPump,
    tray: Option<TrayController>,
    load_error: Option<String>,
    discovery_error: Option<String>,
    action_error: Option<String>,
    credential_error: Option<String>,
    tray_error: Option<String>,
    autostart_error: Option<String>,
    custom_config: Option<PathBuf>,
    updater: update::Updater,
    update_instance: Option<update::install::RunningApp>,
    show_updates: bool,
    /// Started at login: stay hidden if the loaded settings provide a tray icon.
    background: bool,
    /// eframe shows the window after its first frame, so a background start hides it again.
    hide_frames: u8,
    persistence: PersistenceState,
    editor: Option<RemoteEditor>,
    preset_editor: Option<PresetEditor>,
    details: Option<TunnelKey>,
    /// What the command runs, and the equivalent terminal command.
    ssh_command: Option<(String, String)>,
    confirm_remove: Option<RemoteId>,
    removing: HashSet<RemoteId>,
    reset_confirm: bool,
    closing: bool,
    force_exit: bool,
    exit_ready: bool,
    auth_key: Option<(TunnelKey, AttemptId, u64)>,
    password: String,
    focus_add_remote: bool,
}
impl PorterApp {
    pub fn new(
        path: PathBuf,
        instance: SingleInstanceGuard,
        ctx: egui::Context,
        custom_config: bool,
        background: bool,
    ) -> Self {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new({
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        });
        Self {
            config: None,
            storage: StorageWorker::start(path.clone(), wake.clone()),
            discovery: DiscoveryWorker::new(wake.clone()),
            entries: vec![],
            supervisor: TunnelSupervisor::with_backend_for_config(
                Arc::new(porter::process::NativeProcessBackend),
                wake,
                Some(path.clone()),
            ),
            instance: instance.start_signal_pump(ctx),
            tray: None,
            load_error: None,
            discovery_error: None,
            action_error: None,
            credential_error: None,
            tray_error: None,
            autostart_error: None,
            custom_config: custom_config.then_some(path),
            updater: update::Updater::default(),
            update_instance: update::install::RunningApp::register(),
            show_updates: false,
            background,
            hide_frames: if background { 3 } else { 0 },
            persistence: PersistenceState::default(),
            editor: None,
            preset_editor: None,
            details: None,
            ssh_command: None,
            confirm_remove: None,
            removing: HashSet::new(),
            reset_confirm: false,
            closing: false,
            force_exit: false,
            exit_ready: false,
            auth_key: None,
            password: String::new(),
            focus_add_remote: false,
        }
    }
    fn can_restart(&self, snapshots: &HashMap<TunnelKey, TunnelSnapshot>) -> bool {
        self.config.is_some()
            && self.persistence.can_exit()
            && !self.supervisor.credentials_pending()
            && self.editor.is_none()
            && self.preset_editor.is_none()
            && !snapshots.values().any(|s| s.active)
    }
    fn dirty(&mut self) {
        self.persistence.edited(Instant::now());
    }
    fn send(&mut self, command: SupervisorCommand) {
        if let Err(e) = self.supervisor.send(command) {
            self.action_error = Some(e);
        }
    }
    fn save(&mut self) {
        if self.persistence.saving.is_some()
            || self.persistence.revision == self.persistence.saved_revision
            || self.config.is_none()
        {
            return;
        }
        let command = StoreCommand::Save {
            revision: self.persistence.revision,
            config: self.config.clone().unwrap(),
        };
        match self.storage.send(command) {
            Ok(()) => self.persistence.submitted(),
            Err(e) => {
                self.persistence.error = Some(e);
                self.persistence.save_at = None;
            }
        }
    }
    fn storage_action(&mut self, command: StoreCommand) {
        if let Err(e) = self.storage.send(command) {
            self.load_error = Some(e);
        }
    }
    fn show_window(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
    fn forget_password(&mut self, id: RemoteId) -> bool {
        self.clear_auth();
        if let Err(error) = self.supervisor.send(SupervisorCommand::Forget(id)) {
            self.action_error = Some(error);
            return false;
        }
        if let Some(config) = &mut self.config {
            let before = config.saved_passwords.len();
            config
                .saved_passwords
                .retain(|saved| saved.identity.remote != id);
            if config.saved_passwords.len() != before {
                self.dirty();
            }
        }
        self.credential_error = None;
        true
    }
    fn process_action(&mut self, action: Action, snapshots: &HashMap<TunnelKey, TunnelSnapshot>) {
        match action {
            Action::Dirty => self.dirty(),
            Action::Start(key) => {
                if self.closing || self.removing.contains(&key.remote_id) {
                    return;
                }
                if let Some(c) = &self.config
                    && let Some(r) = c.remotes.iter().find(|r| r.id == key.remote_id)
                    && let Some(p) = r.port(key.port_id)
                {
                    self.send(SupervisorCommand::Start(StartSpec::new(r, p)));
                }
            }
            Action::StartPreset(id, index) => {
                if self.closing || self.removing.contains(&id) {
                    return;
                }
                let specs: Vec<_> = self
                    .remote(id)
                    .and_then(|r| {
                        let ports = &r.presets.get(index)?.ports;
                        Some(ports.iter().map(|p| StartSpec::new(r, p)).collect())
                    })
                    .unwrap_or_default();
                for spec in specs {
                    if !snapshots.get(&spec.key).is_some_and(|s| s.active) {
                        self.send(SupervisorCommand::Start(spec));
                    }
                }
            }
            Action::StopPreset(id, index) => {
                self.clear_auth();
                for key in self.preset_keys(id, index) {
                    self.send(SupervisorCommand::Stop { key, remove: false });
                }
            }
            Action::Stop(key) => {
                self.clear_auth();
                self.send(SupervisorCommand::Stop { key, remove: false });
            }
            Action::Forget(id) => {
                self.forget_password(id);
            }
            Action::AddPort(id, preset) => {
                let result = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == id))
                    .map(|r| {
                        let port = PortConfig::new(r.allocate_port()?);
                        match preset {
                            Some(i) => {
                                let preset = r.presets.get_mut(i).ok_or("Preset not found")?;
                                preset.ports.push(port);
                                preset.expanded = true;
                            }
                            None => r.ports.push(port),
                        }
                        r.expanded = true;
                        Ok::<(), String>(())
                    });
                match result {
                    Some(Ok(())) => self.dirty(),
                    Some(Err(e)) => self.action_error = Some(e),
                    None => {}
                }
            }
            Action::Edit(id) => {
                if snapshots.iter().any(|(k, s)| k.remote_id == id && s.active) {
                    return;
                }
                self.editor = self
                    .config
                    .as_ref()
                    .and_then(|c| c.remotes.iter().find(|r| r.id == id))
                    .map(RemoteEditor::from_remote);
            }
            Action::RemovePort(key) => {
                if snapshots.get(&key).is_some_and(|s| s.active) {
                    return;
                }
                self.clear_auth();
                self.send(SupervisorCommand::Stop { key, remove: true });
                if let Some(r) = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == key.remote_id))
                {
                    r.ports.retain(|p| p.id != key.port_id);
                    for preset in &mut r.presets {
                        preset.ports.retain(|p| p.id != key.port_id);
                    }
                    self.dirty();
                }
            }
            Action::MovePort { key, preset, index } => {
                if let Some(r) = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == key.remote_id))
                    && r.move_port(key.port_id, preset, index)
                {
                    self.dirty();
                }
            }
            Action::NewPreset(id) => {
                self.preset_editor = self.remote(id).map(PresetEditor::new);
            }
            Action::LoadPreset(id) => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("Porter preset", &["json"])
                    .pick_file()
                else {
                    return;
                };
                let result = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == id))
                    .map(|r| preset::load_into(r, &path).map(|()| r.expanded = true));
                match result {
                    Some(Ok(())) => {
                        self.action_error = None;
                        self.dirty();
                    }
                    Some(Err(e)) => self.action_error = Some(e),
                    None => {}
                }
            }
            Action::SavePreset(id, index, save_as) => {
                let Some(preset) = self.remote(id).and_then(|r| r.presets.get(index)) else {
                    return;
                };
                let path = match &preset.file {
                    Some(file) if !save_as => Some(file.clone()),
                    file => {
                        let mut dialog = rfd::FileDialog::new()
                            .add_filter("Porter preset", &["json"])
                            .set_file_name(format!("{}.json", preset.name.trim()));
                        if let Some(dir) = file.as_ref().and_then(|f| f.parent()) {
                            dialog = dialog.set_directory(dir);
                        }
                        dialog.save_file()
                    }
                };
                let Some(path) = path else {
                    return;
                };
                if let Err(e) = preset::save(&path, preset) {
                    self.action_error = Some(e);
                    return;
                }
                self.action_error = None;
                if let Some(preset) = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == id))
                    .and_then(|r| r.presets.get_mut(index))
                    && preset.file.as_ref() != Some(&path)
                {
                    preset.file = Some(path);
                    self.dirty();
                }
            }
            Action::PresetCommand(id, index) => {
                self.ssh_command = self.remote(id).and_then(|r| {
                    let preset = r.presets.get(index)?;
                    Some((
                        format!("the forwards of preset \"{}\"", preset.name),
                        porter::ssh::shell_command(&r.target, &preset.ports),
                    ))
                });
            }
            Action::RemoteCommand(id) => {
                self.ssh_command = self.remote(id).map(|r| {
                    let ports: Vec<_> = r.all_ports().cloned().collect();
                    (
                        format!("all forwards of {}", r.display_name()),
                        porter::ssh::shell_command(&r.target, &ports),
                    )
                });
            }
            Action::PortCommand(key) => {
                self.ssh_command = self.remote(key.remote_id).and_then(|r| {
                    let port = r.port(key.port_id)?;
                    Some((
                        format!("the forward {}", ui::port_summary(port)),
                        porter::ssh::shell_command(&r.target, std::slice::from_ref(port)),
                    ))
                });
            }
            Action::RemovePreset(id, index) => {
                let keys = self.preset_keys(id, index);
                if keys
                    .iter()
                    .any(|k| snapshots.get(k).is_some_and(|s| s.active))
                {
                    return;
                }
                self.clear_auth();
                for key in keys {
                    self.send(SupervisorCommand::Stop { key, remove: true });
                }
                if let Some(r) = self
                    .config
                    .as_mut()
                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == id))
                    && index < r.presets.len()
                {
                    r.presets.remove(index);
                    self.dirty();
                }
            }
            Action::RemoveRemote(id) => {
                if snapshots.iter().any(|(k, s)| k.remote_id == id && s.active) {
                    self.confirm_remove = Some(id);
                } else {
                    self.remove_remote(id);
                }
            }
            Action::Details(key) => self.details = Some(key),
        }
    }
    fn remote(&self, id: RemoteId) -> Option<&RemoteConfig> {
        self.config.as_ref()?.remotes.iter().find(|r| r.id == id)
    }
    fn preset_keys(&self, id: RemoteId, index: usize) -> Vec<TunnelKey> {
        self.remote(id)
            .and_then(|r| r.presets.get(index))
            .map(|p| {
                p.ports
                    .iter()
                    .map(|port| TunnelKey {
                        remote_id: id,
                        port_id: port.id,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    fn remove_remote(&mut self, id: RemoteId) {
        if !self.forget_password(id) {
            return;
        }
        if let Some(c) = &self.config {
            let keys: Vec<_> = c
                .remotes
                .iter()
                .filter(|r| r.id == id)
                .flat_map(|r| {
                    r.all_ports().map(move |p| TunnelKey {
                        remote_id: id,
                        port_id: p.id,
                    })
                })
                .collect();
            for key in keys {
                self.send(SupervisorCommand::Stop { key, remove: true });
            }
        }
        self.removing.insert(id);
    }
    fn clear_auth(&mut self) {
        drop(Secret::take(&mut self.password));
        self.auth_key = None;
    }
}
impl eframe::App for PorterApp {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if self.exit_ready {
            return;
        }
        if let Some(c) = &self.config {
            theme::set_mode(ctx, c.settings.theme);
        }
        for event in self.storage.events() {
            match event {
                StoreEvent::Loaded(outcome) => match outcome {
                    LoadOutcome::Missing(c) | LoadOutcome::Loaded(c) => {
                        if let Err(error) = self
                            .supervisor
                            .send(SupervisorCommand::LoadPasswords(c.saved_passwords.clone()))
                        {
                            self.credential_error = Some(error);
                        }
                        // Keeps the login item pointing at this executable after a move.
                        // Debug builds would redirect it to target/debug.
                        if c.settings.start_at_login && !cfg!(debug_assertions) {
                            self.autostart_error =
                                autostart::set(true, self.custom_config.as_deref()).err();
                        }
                        self.config = Some(c);
                        update::install::ready();
                        self.load_error = None;
                        self.persistence = PersistenceState::default();
                    }
                    LoadOutcome::RecoveryRequired(e) => {
                        // Let the helper restore the old version if this one cannot load the config.
                        if update::install::starting_update() {
                            self.closing = true;
                        }
                        self.config = None;
                        self.load_error = Some(e);
                    }
                },
                StoreEvent::Saved { revision, result } => {
                    self.persistence.acknowledge(revision, result)
                }
            }
        }

        if let Some(mut update) = self.supervisor.take_credential_update() {
            self.credential_error = update.error;
            if let Some(config) = &mut self.config {
                update.passwords.retain(|saved| {
                    !self.removing.contains(&saved.identity.remote)
                        && config.remotes.iter().any(|r| {
                            r.id == saved.identity.remote && r.target == saved.identity.target
                        })
                });
                if config.saved_passwords != update.passwords {
                    config.saved_passwords = update.passwords;
                    self.dirty();
                }
            }
        }

        for result in self.discovery.results() {
            match result {
                Ok(entries) => {
                    self.entries = entries;
                    self.discovery_error = None;
                }
                Err(e) => self.discovery_error = Some(e),
            }
        }
        let tray_requested = self
            .config
            .as_ref()
            .is_some_and(|c| c.settings.minimize_to_tray);
        if tray_requested && self.tray.is_none() && self.tray_error.is_none() {
            match TrayController::new(ctx.clone()) {
                Ok(t) => self.tray = Some(t),
                Err(e) => self.tray_error = Some(e),
            }
        }
        if !tray_requested {
            self.tray = None;
        }
        if self.hide_frames > 0 {
            self.hide_frames -= 1;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            ctx.request_repaint();
        }
        if self.background && (self.config.is_some() || self.load_error.is_some()) {
            self.background = false;
            // Without a tray icon there would be no way to reach a hidden window.
            if self.tray.is_none() {
                self.hide_frames = 0;
                Self::show_window(ctx);
            }
        }
        let commands = self.tray.as_ref().map(|t| t.poll()).unwrap_or_default();
        for command in commands {
            match command {
                TrayCommand::Show => {
                    Self::show_window(ctx);
                }
                TrayCommand::Exit => self.closing = true,
            }
        }
        if self.instance.drain_show_requests() > 0 {
            Self::show_window(ctx);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if tray_requested && !self.closing {
                if self.tray.is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                } else {
                    self.closing = true;
                }
            } else {
                self.closing = true;
            }
        }
        let snapshots = self.supervisor.snapshots();
        let finished: Vec<_> = self
            .removing
            .iter()
            .copied()
            .filter(|id| {
                !snapshots
                    .iter()
                    .any(|(k, s)| k.remote_id == *id && s.active)
            })
            .collect();
        for id in finished {
            if let Some(c) = &mut self.config {
                c.remotes.retain(|r| r.id != id);
            }
            self.removing.remove(&id);
            self.focus_add_remote = true;
            self.dirty();
        }
        if self
            .persistence
            .save_at
            .is_some_and(|at| Instant::now() >= at)
            && self.persistence.saving.is_none()
        {
            self.save();
        }
        if let Some(at) = self.persistence.save_at {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        if let Some(config) = &mut self.config {
            let (restart, changed) = self.updater.poll(ctx, &mut config.settings);
            if changed {
                self.dirty();
            }
            self.closing |= restart;
        }
        // Terminal updates target only the default configuration, and must
        // never interrupt a tunnel or discard an unfinished edit.
        if self.custom_config.is_none()
            && self.can_restart(&snapshots)
            && let Some(instance) = &mut self.update_instance
        {
            ctx.request_repaint_after(Duration::from_secs(1));
            self.closing |= instance.restart_requested();
        }
        if self.closing && !self.updater.installing() {
            for (key, s) in &snapshots {
                if s.active {
                    self.send(SupervisorCommand::Stop {
                        key: *key,
                        remove: false,
                    });
                }
            }
            if self.persistence.error.is_none() && !self.force_exit {
                self.save();
            }
            if snapshots.values().all(|s| !s.active)
                && !self.supervisor.credentials_pending()
                && (self.persistence.can_exit()
                    || self.force_exit && self.persistence.saving.is_none())
            {
                self.exit_ready = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let snapshots = self.supervisor.snapshots();
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: 14,
                bottom: 12,
            }))
            .show(ui, |ui| {
                if self.updater.installing() {
                    ui.disable();
                }
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let add_remote = ui.add_enabled(
                            self.config.is_some() && !self.closing,
                            theme::primary(ui, "Add remote"),
                        );
                        if self.focus_add_remote {
                            add_remote.request_focus();
                            self.focus_add_remote = false;
                        }
                        if add_remote.clicked() {
                            self.editor = Some(RemoteEditor::default());
                        }
                        let label = if self.updater.available() {
                            "Settings • Update"
                        } else {
                            "Settings"
                        };
                        let settings = egui::Button::new(label).frame_when_inactive(false);
                        egui::containers::menu::MenuButton::from_button(settings).ui(ui, |ui| {
                            if ui.button("Refresh SSH config").clicked() {
                                self.discovery.refresh();
                                ui.close();
                            }
                            if let Some(c) = &mut self.config
                                && theme::checkbox(
                                    ui,
                                    true,
                                    &mut c.settings.minimize_to_tray,
                                    "Close to tray",
                                )
                                .changed()
                            {
                                self.tray_error = None;
                                self.dirty();
                            }
                            if let Some(c) = &mut self.config {
                                let mut login = c.settings.start_at_login;
                                if theme::checkbox(ui, true, &mut login, "Start at login").changed()
                                {
                                    match autostart::set(login, self.custom_config.as_deref()) {
                                        Ok(()) => {
                                            c.settings.start_at_login = login;
                                            self.autostart_error = None;
                                            self.dirty();
                                        }
                                        Err(e) => self.autostart_error = Some(e),
                                    }
                                }
                            }
                            if let Some(c) = &mut self.config {
                                ui.separator();
                                let changed = ui
                                    .horizontal(|ui| {
                                        ui.label("Theme");
                                        let mut changed = false;
                                        for (mode, label) in [
                                            (ThemeMode::System, "System"),
                                            (ThemeMode::Light, "Light"),
                                            (ThemeMode::Dark, "Dark"),
                                        ] {
                                            changed |= ui
                                                .selectable_value(&mut c.settings.theme, mode, label)
                                                .changed();
                                        }
                                        changed
                                    })
                                    .inner;
                                if changed {
                                    theme::set_mode(ui.ctx(), c.settings.theme);
                                    self.dirty();
                                }
                            }
                            ui.separator();
                            if self.config.is_some() && ui.button("Updates…").clicked() {
                                self.show_updates = true;
                                ui.close();
                            }
                            ui.label(concat!("Porter v", env!("CARGO_PKG_VERSION")));
                        });
                        let status = if self.persistence.saving.is_some() {
                            Some("Saving…")
                        } else if self.persistence.revision != self.persistence.saved_revision {
                            Some("Unsaved changes")
                        } else {
                            None
                        };
                        if let Some(status) = status {
                            ui.label(egui::RichText::new(status).size(12.0).weak());
                        }
                    });
                });
                ui.add_space(12.0);
                let error = theme::palette(ui).error;
                if self.config.is_none() {
                    if let Some(message) = self.load_error.clone() {
                        theme::banner(ui, error, |ui| {
                            ui.strong(
                                "Configuration recovery required. Writes and tunnel starts are blocked.",
                            );
                            ui.label(message);
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.button("Retry loading").clicked() {
                                self.storage_action(StoreCommand::Load);
                            }
                            if ui.button("Restore validated backup").clicked() {
                                self.storage_action(StoreCommand::Restore);
                            }
                            if ui.button("Reset configuration").clicked() {
                                self.reset_confirm = true;
                            }
                        });
                    } else {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.weak("Loading configuration…");
                        });
                    }
                    ui.add_space(8.0);
                }
                for message in [
                    &self.discovery_error,
                    &self.persistence.error,
                    &self.action_error,
                    &self.credential_error,
                    &self.tray_error,
                    &self.autostart_error,
                ]
                .into_iter()
                .flatten()
                {
                    theme::banner(ui, error, |ui| {
                        ui.label(message);
                    });
                }
                if self.persistence.error.is_some() && ui.button("Retry save").clicked() {
                    self.persistence.error = None;
                    self.save();
                }
                let mut actions = vec![];
                ui.add_enabled_ui(!self.closing, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if let Some(c) = &mut self.config {
                            let blocks = preset::blocks(c, |k| {
                                snapshots.get(&k).is_some_and(|s| s.active)
                            });
                            actions = ui::remote_rows(ui, c, &snapshots, &blocks);
                        }
                    });
                });
                for action in actions {
                    self.process_action(action, &snapshots);
                }
            });
        self.dialogs(ui.ctx(), &snapshots);
    }
}
impl Drop for PorterApp {
    fn drop(&mut self) {
        self.clear_auth();
        let _ = self.supervisor.send(SupervisorCommand::Shutdown);
    }
}
