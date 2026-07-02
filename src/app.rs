use std::collections::HashMap;
use std::path::PathBuf;
use eframe::egui::{self, Color32, RichText, Sense, Vec2};

use crate::config::{
    default_config_path, load_config, next_port_id, next_remote_id, save_config, AppConfig,
    PortConfig, RemoteConfig, SshTarget,
};
use crate::single_instance::{SingleInstanceGuard, SingleInstanceSignalPump};
use crate::ssh_config::{load_user_ssh_config, SshHostEntry};
use crate::tray::{TrayCommand, TrayController, TrayEventPump};
use crate::tunnel::{TunnelKey, TunnelManager, TunnelSnapshot, TunnelStatus};

pub struct PorterApp {
    config: AppConfig,
    config_path: PathBuf,
    ssh_entries: Vec<SshHostEntry>,
    tunnels: TunnelManager,
    remote_passwords: HashMap<u64, String>,
    tray: Option<TrayController>,
    tray_events: Option<TrayEventPump>,
    single_instance: Option<SingleInstanceSignalPump>,
    add_dialog: AddRemoteDialog,
    password_prompt: Option<PasswordPrompt>,
    dirty: bool,
    load_warning: Option<String>,
    save_error: Option<String>,
    tray_error: Option<String>,
    shutting_down: bool,
}

impl PorterApp {
    pub fn new(single_instance: Option<SingleInstanceGuard>, ctx: egui::Context) -> Self {
        let config_path = default_config_path();
        let (config, load_warning) = match load_config(&config_path) {
            Ok(config) => (config, None),
            Err(error) => (AppConfig::default(), Some(error)),
        };
        let (ssh_entries, ssh_warning) = match load_user_ssh_config() {
            Ok(entries) => (entries, None),
            Err(error) => (Vec::new(), Some(error)),
        };

        Self {
            config,
            config_path,
            ssh_entries,
            tunnels: TunnelManager::default(),
            remote_passwords: HashMap::new(),
            tray: None,
            tray_events: None,
            single_instance: single_instance
                .map(|single_instance| single_instance.start_signal_pump(ctx)),
            add_dialog: AddRemoteDialog::default(),
            password_prompt: None,
            dirty: false,
            load_warning: load_warning.or(ssh_warning),
            save_error: None,
            tray_error: None,
            shutting_down: false,
        }
    }

    fn save_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }

        match save_config(&self.config_path, &self.config) {
            Ok(()) => {
                self.save_error = None;
                self.dirty = false;
            }
            Err(error) => {
                self.save_error = Some(error);
            }
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn ensure_tray(&mut self, ctx: &egui::Context) {
        if self.tray.is_some() {
            return;
        }

        let events = self
            .tray_events
            .get_or_insert_with(|| TrayEventPump::new(ctx.clone()))
            .clone();

        match TrayController::new(events) {
            Ok(tray) => {
                self.tray = Some(tray);
                self.tray_error = None;
            }
            Err(error) => {
                self.tray_error = Some(error);
            }
        }
    }

    fn show_window(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn disable_tray(&mut self) {
        self.tray = None;
    }

    fn shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;
        self.tunnels.stop_all();
        let _ = save_config(&self.config_path, &self.config);
    }

    fn add_remote(&mut self, remote: RemoteConfig) {
        self.config.remotes.push(remote);
        self.mark_dirty();
    }

    fn remove_remote(&mut self, remote_id: u64) {
        self.tunnels.remove_remote(remote_id);
        self.remote_passwords.remove(&remote_id);
        self.config.remotes.retain(|remote| remote.id != remote_id);
        self.mark_dirty();
    }

    fn add_port(&mut self, remote_id: u64) {
        if let Some(remote) = self
            .config
            .remotes
            .iter_mut()
            .find(|remote| remote.id == remote_id)
        {
            let id = next_port_id(remote);
            remote.ports.push(PortConfig {
                id,
                ..PortConfig::default()
            });
            remote.expanded = true;
            self.mark_dirty();
        }
    }

    fn remove_port(&mut self, remote_id: u64, port_id: u64) {
        self.tunnels.remove_port(remote_id, port_id);
        if let Some(remote) = self
            .config
            .remotes
            .iter_mut()
            .find(|remote| remote.id == remote_id)
        {
            remote.ports.retain(|port| port.id != port_id);
            self.mark_dirty();
        }
    }

    fn toggle_port(
        &mut self,
        remote_id: u64,
        port_id: u64,
        enable: bool,
        ctx: &egui::Context,
    ) {
        if enable {
            let Some(remote) = self
                .config
                .remotes
                .iter()
                .find(|remote| remote.id == remote_id)
                .cloned()
            else {
                return;
            };
            let Some(port) = remote
                .ports
                .iter()
                .find(|port| port.id == port_id)
                .cloned()
            else {
                return;
            };
            let password = self.remote_passwords.get(&remote_id).map(String::as_str);
            self.tunnels.start(&remote, &port, password, ctx);
        } else {
            self.tunnels.stop(remote_id, port_id);
        }
    }

    fn retry_port_with_saved_password(
        &mut self,
        remote_id: u64,
        port_id: u64,
        ctx: &egui::Context,
    ) {
        let Some(remote) = self
            .config
            .remotes
            .iter()
            .find(|remote| remote.id == remote_id)
            .cloned()
        else {
            return;
        };
        let Some(port) = remote
            .ports
            .iter()
            .find(|port| port.id == port_id)
            .cloned()
        else {
            return;
        };

        let password = self.remote_passwords.get(&remote_id).map(String::as_str);
        self.tunnels.start(&remote, &port, password, ctx);
    }

    fn open_password_prompt_if_needed(&mut self) -> bool {
        if self.password_prompt.is_some() {
            return false;
        }

        let snapshots = self.tunnels.snapshot();
        for remote in &self.config.remotes {
            if !matches!(remote.target, SshTarget::Custom { .. }) {
                continue;
            }

            for port in &remote.ports {
                let key = TunnelKey {
                    remote_id: remote.id,
                    port_id: port.id,
                };
                let Some(TunnelStatus::PasswordRequired(message)) =
                    snapshots.get(&key).map(|snapshot| &snapshot.status)
                else {
                    continue;
                };

                self.remote_passwords.remove(&remote.id);
                self.password_prompt = Some(PasswordPrompt {
                    remote_id: remote.id,
                    port_id: port.id,
                    remote_name: remote.display_name(),
                    remote_port: port.remote_port,
                    local_port: port.local_port,
                    message: message.clone(),
                    password: String::new(),
                    error: None,
                });
                return true;
            }
        }

        false
    }

    fn remote_status(
        remote: &RemoteConfig,
        snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    ) -> RemoteStatus {
        let mut running = 0;
        let mut connecting = 0;
        let mut errors = 0;

        for port in &remote.ports {
            let key = TunnelKey {
                remote_id: remote.id,
                port_id: port.id,
            };
            match snapshots.get(&key).map(|snapshot| &snapshot.status) {
                Some(TunnelStatus::Connecting) => connecting += 1,
                Some(TunnelStatus::Running) => running += 1,
                Some(TunnelStatus::PasswordRequired(_)) | Some(TunnelStatus::Error(_)) => errors += 1,
                _ => {}
            }
        }

        match (running, connecting, errors) {
            (0, 0, 0) => RemoteStatus::Idle,
            (_, 0, 0) => RemoteStatus::Connected,
            (0, _, 0) => RemoteStatus::Connecting,
            (0, 0, _) => RemoteStatus::Error,
            _ => RemoteStatus::Partial,
        }
    }

    fn show_top_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<UiAction>) {
        let row_height = ui.spacing().interact_size.y;
        let center = egui::pos2(
            ui.available_rect_before_wrap().center().x,
            ui.cursor().top() + row_height / 2.0,
        );
        ui.painter().text(
            center,
            egui::Align2::CENTER_CENTER,
            format!("Porter v{}", env!("CARGO_PKG_VERSION")),
            egui::TextStyle::Body.resolve(ui.style()),
            Color32::from_gray(130),
        );

        ui.horizontal(|ui| {
            if ui.button("Add remote").clicked() {
                self.add_dialog.open = true;
                if self.add_dialog.selected_alias.is_empty() {
                    if let Some(entry) = self.ssh_entries.first() {
                        self.add_dialog.selected_alias = entry.alias.clone();
                    }
                }
            }

            ui.separator();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut tray_enabled = self.config.settings.minimize_to_tray;
                if ui.checkbox(&mut tray_enabled, "Minimize to tray").changed() {
                    self.config.settings.minimize_to_tray = tray_enabled;
                    if tray_enabled {
                        self.ensure_tray(ui.ctx());
                        if self.tray.is_none() {
                            self.config.settings.minimize_to_tray = false;
                        }
                    } else {
                        self.disable_tray();
                    }
                    actions.push(UiAction::Dirty);
                }
            });
        });
    }

    fn show_messages(&self, ui: &mut egui::Ui) {
        for message in [
            self.load_warning.as_ref(),
            self.save_error.as_ref(),
            self.tray_error.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            ui.colored_label(Color32::from_rgb(170, 90, 0), message.as_str());
        }
    }

    fn show_remote_list(
        &mut self,
        ui: &mut egui::Ui,
        snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
        actions: &mut Vec<UiAction>,
    ) {
        show_ports_table_header(ui);
        ui.add_space(4.0);

        if self.config.remotes.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.heading("No remotes yet");
                ui.label("Add a host from your SSH config or enter a custom SSH target.");
            });
            return;
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for remote in &mut self.config.remotes {
                    show_remote(ui, remote, snapshots, actions);
                    ui.add_space(8.0);
                }
            });
    }

    fn show_add_remote_dialog(&mut self, ctx: &egui::Context) {
        if !self.add_dialog.open {
            return;
        }

        let ssh_entries = self.ssh_entries.clone();
        let mut open = self.add_dialog.open;
        let mut request_add = false;
        let mut request_cancel = false;

        egui::Window::new("Add remote")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut self.add_dialog.source,
                        AddRemoteSource::SshConfig,
                        "SSH config",
                    );
                    ui.radio_value(
                        &mut self.add_dialog.source,
                        AddRemoteSource::Custom,
                        "Custom",
                    );
                });
                ui.separator();

                match self.add_dialog.source {
                    AddRemoteSource::SshConfig => {
                        if ssh_entries.is_empty() {
                            ui.label("No selectable hosts were found in ~/.ssh/config.");
                        } else {
                            if self.add_dialog.selected_alias.is_empty() {
                                self.add_dialog.selected_alias = ssh_entries[0].alias.clone();
                            }

                            egui::ComboBox::from_label("Host")
                                .selected_text(&self.add_dialog.selected_alias)
                                .show_ui(ui, |ui| {
                                    for entry in &ssh_entries {
                                        let hint = entry
                                            .host_name
                                            .as_ref()
                                            .map(|host| format!("{} ({host})", entry.alias))
                                            .unwrap_or_else(|| entry.alias.clone());
                                        ui.selectable_value(
                                            &mut self.add_dialog.selected_alias,
                                            entry.alias.clone(),
                                            hint,
                                        );
                                    }
                                });
                        }
                    }
                    AddRemoteSource::Custom => {
                        egui::Grid::new("custom_remote_grid")
                            .num_columns(2)
                            .spacing([12.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Host or IP");
                                ui.text_edit_singleline(&mut self.add_dialog.custom_host);
                                ui.end_row();

                                ui.label("Username");
                                ui.text_edit_singleline(&mut self.add_dialog.custom_username);
                                ui.end_row();

                                ui.label("SSH port");
                                ui.text_edit_singleline(&mut self.add_dialog.custom_ssh_port);
                                ui.end_row();

                                ui.label("Password");
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut self.add_dialog.custom_password,
                                    )
                                    .password(true),
                                );
                                ui.end_row();
                            });
                    }
                }

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Label");
                    ui.text_edit_singleline(&mut self.add_dialog.label);
                });

                if let Some(error) = &self.add_dialog.error {
                    ui.colored_label(Color32::from_rgb(190, 60, 50), error.as_str());
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Add").clicked() {
                        request_add = true;
                    }
                    if ui.button("Cancel").clicked() {
                        request_cancel = true;
                    }
                });
            });

        if request_cancel {
            open = false;
            self.add_dialog.error = None;
        }

        self.add_dialog.open = open;

        if request_add {
            match self.build_remote_from_dialog() {
                Ok(remote) => {
                    if matches!(remote.target, SshTarget::Custom { .. }) {
                        if let Some(password) = non_empty(self.add_dialog.custom_password.trim()) {
                            self.remote_passwords.insert(remote.id, password);
                        }
                    }
                    self.add_remote(remote);
                    self.add_dialog = AddRemoteDialog::default();
                }
                Err(error) => {
                    self.add_dialog.error = Some(error);
                    self.add_dialog.open = true;
                }
            }
        }
    }

    fn show_password_dialog(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.password_prompt.as_mut() else {
            return;
        };

        let mut open = true;
        let mut request_submit = false;
        let mut request_cancel = false;

        egui::Window::new("SSH password required")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_min_width(420.0);
                ui.label(RichText::new(prompt.remote_name.as_str()).strong());
                ui.label(format!(
                    "Remote port {} to local port {}",
                    prompt.remote_port, prompt.local_port
                ));
                ui.colored_label(Color32::from_rgb(170, 90, 0), prompt.message.as_str());
                ui.separator();
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut prompt.password)
                        .password(true)
                        .desired_width(f32::INFINITY),
                );

                if let Some(error) = &prompt.error {
                    ui.colored_label(Color32::from_rgb(190, 60, 50), error.as_str());
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Connect").clicked() {
                        request_submit = true;
                    }
                    if ui.button("Cancel").clicked() {
                        request_cancel = true;
                    }
                });
            });

        if request_submit {
            let Some(prompt) = self.password_prompt.as_mut() else {
                return;
            };
            if prompt.password.trim().is_empty() {
                prompt.error = Some("Enter a password to retry this tunnel.".to_owned());
                return;
            }

            let remote_id = prompt.remote_id;
            let port_id = prompt.port_id;
            let password = prompt.password.clone();
            self.remote_passwords.insert(remote_id, password);
            self.password_prompt = None;
            self.retry_port_with_saved_password(remote_id, port_id, ctx);
        } else if request_cancel || !open {
            if let Some(prompt) = self.password_prompt.take() {
                self.tunnels.stop(prompt.remote_id, prompt.port_id);
            }
        }
    }

    fn build_remote_from_dialog(&self) -> Result<RemoteConfig, String> {
        let label = non_empty(self.add_dialog.label.trim());
        let target = match self.add_dialog.source {
            AddRemoteSource::SshConfig => {
                let alias = self.add_dialog.selected_alias.trim();
                if alias.is_empty() {
                    return Err("Choose an SSH config host first.".to_owned());
                }

                let host_name = self
                    .ssh_entries
                    .iter()
                    .find(|entry| entry.alias == alias)
                    .and_then(|entry| entry.host_name.clone());

                SshTarget::Config {
                    alias: alias.to_owned(),
                    host_name,
                }
            }
            AddRemoteSource::Custom => {
                let host = self.add_dialog.custom_host.trim();
                if host.is_empty() {
                    return Err("Enter a host name or IP address.".to_owned());
                }

                let port = parse_optional_port(&self.add_dialog.custom_ssh_port)?;
                SshTarget::Custom {
                    host: host.to_owned(),
                    username: non_empty(self.add_dialog.custom_username.trim()),
                    port,
                }
            }
        };

        Ok(RemoteConfig {
            id: next_remote_id(&self.config),
            label,
            target,
            expanded: true,
            ports: Vec::new(),
        })
    }
}

impl eframe::App for PorterApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.config.settings.minimize_to_tray
            && self.tray.is_none()
            && self.tray_error.is_none()
        {
            self.ensure_tray(ctx);
        }

        let tray_commands = self
            .tray
            .as_ref()
            .map(TrayController::poll)
            .unwrap_or_default();

        for command in tray_commands {
            match command {
                TrayCommand::Show => Self::show_window(ctx),
                TrayCommand::Exit => {
                    self.shutdown();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }

        if self
            .single_instance
            .as_ref()
            .map(SingleInstanceSignalPump::drain_show_requests)
            .unwrap_or_default()
            > 0
        {
            Self::show_window(ctx);
        }

        if ctx.input(|input| input.viewport().close_requested()) {
            if self.config.settings.minimize_to_tray && self.tray.is_some() && !self.shutting_down {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                self.shutdown();
            }
        }

        let tunnel_changed = self.tunnels.poll();
        let prompt_opened = self.open_password_prompt_if_needed();
        if tunnel_changed || prompt_opened {
            ctx.request_repaint();
        }

        self.save_if_dirty();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let snapshots = self.tunnels.snapshot();
        let mut actions = Vec::new();

        self.show_top_bar(ui, &mut actions);
        ui.separator();
        self.show_messages(ui);
        self.show_remote_list(ui, &snapshots, &mut actions);

        self.show_add_remote_dialog(ui.ctx());
        self.show_password_dialog(ui.ctx());

        let had_actions = !actions.is_empty();
        for action in actions {
            match action {
                UiAction::Dirty => self.mark_dirty(),
                UiAction::AddPort(remote_id) => self.add_port(remote_id),
                UiAction::RemoveRemote(remote_id) => self.remove_remote(remote_id),
                UiAction::RemovePort(remote_id, port_id) => self.remove_port(remote_id, port_id),
                UiAction::TogglePort {
                    remote_id,
                    port_id,
                    enable,
                } => self.toggle_port(remote_id, port_id, enable, ui.ctx()),
            }
        }

        if had_actions {
            self.save_if_dirty();
            ui.ctx().request_repaint();
        }
    }
}

impl Drop for PorterApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteStatus {
    Idle,
    Connecting,
    Connected,
    Partial,
    Error,
}

impl RemoteStatus {
    fn color(self) -> Color32 {
        match self {
            Self::Idle => Color32::from_gray(120),
            Self::Connecting => Color32::from_rgb(0, 120, 170),
            Self::Connected => Color32::from_rgb(46, 125, 50),
            Self::Partial => Color32::from_rgb(218, 165, 32),
            Self::Error => Color32::from_rgb(190, 60, 50),
        }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Partial => "partial",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiAction {
    Dirty,
    AddPort(u64),
    RemoveRemote(u64),
    RemovePort(u64, u64),
    TogglePort {
        remote_id: u64,
        port_id: u64,
        enable: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AddRemoteDialog {
    open: bool,
    source: AddRemoteSource,
    selected_alias: String,
    custom_host: String,
    custom_username: String,
    custom_ssh_port: String,
    custom_password: String,
    label: String,
    error: Option<String>,
}

impl Default for AddRemoteDialog {
    fn default() -> Self {
        Self {
            open: false,
            source: AddRemoteSource::SshConfig,
            selected_alias: String::new(),
            custom_host: String::new(),
            custom_username: String::new(),
            custom_ssh_port: "22".to_owned(),
            custom_password: String::new(),
            label: String::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PasswordPrompt {
    remote_id: u64,
    port_id: u64,
    remote_name: String,
    remote_port: u16,
    local_port: u16,
    message: String,
    password: String,
    error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddRemoteSource {
    SshConfig,
    Custom,
}

fn show_remote(
    ui: &mut egui::Ui,
    remote: &mut RemoteConfig,
    snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    actions: &mut Vec<UiAction>,
) {
    let status = PorterApp::remote_status(remote, snapshots);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            if ui.small_button(if remote.expanded { "v" } else { ">" }).clicked() {
                remote.expanded = !remote.expanded;
                actions.push(UiAction::Dirty);
            }

            status_dot(ui, status.color(), status.text());
            ui.label(RichText::new(remote.display_name()).strong());
            let target_hint = remote.target_hint();
            if !target_hint.is_empty() {
                ui.label(RichText::new(target_hint).color(Color32::from_gray(130)));
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Remove").clicked() {
                    actions.push(UiAction::RemoveRemote(remote.id));
                }
                if ui.button("Add port").clicked() {
                    actions.push(UiAction::AddPort(remote.id));
                }
            });
        });

        if remote.expanded {
            ui.add_space(8.0);
            if remote.ports.is_empty() {
                ui.label("No ports for this remote yet.");
            } else {
                show_ports_table(ui, remote, snapshots, actions);
            }
        }
    });
}

const PORT_NUMBER_COLUMN_WIDTH: f32 = 58.0;
const PORT_ENABLED_COLUMN_WIDTH: f32 = 58.0;
const PORT_STATUS_COLUMN_WIDTH: f32 = 128.0;
const PORT_ACTION_COLUMN_WIDTH: f32 = 70.0;
const PORT_TABLE_SPACING: [f32; 2] = [12.0, 8.0];

fn show_ports_table_header(ui: &mut egui::Ui) {
    let content_inset = egui::Frame::group(ui.style()).total_margin().left;

    ui.horizontal(|ui| {
        ui.add_space(content_inset);

        egui::Grid::new("ports_header")
            .num_columns(5)
            .spacing(PORT_TABLE_SPACING)
            .show(ui, |ui| {
                show_ports_header_cell(ui, PORT_NUMBER_COLUMN_WIDTH, "Remote");
                show_ports_header_cell(ui, PORT_NUMBER_COLUMN_WIDTH, "Local");
                show_ports_header_cell(ui, PORT_ENABLED_COLUMN_WIDTH, "Enabled");
                show_ports_header_cell_left(ui, PORT_STATUS_COLUMN_WIDTH, "Status");
                show_ports_header_cell(ui, PORT_ACTION_COLUMN_WIDTH, "");
                ui.end_row();
            });
    });
}

fn show_ports_header_cell(ui: &mut egui::Ui, width: f32, label: &str) {
    let row_height = ui.spacing().interact_size.y;
    let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());

    if label.is_empty() {
        return;
    }

    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
}

fn show_ports_header_cell_left(ui: &mut egui::Ui, width: f32, label: &str) {
    let row_height = ui.spacing().interact_size.y;
    let (rect, _response) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());

    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        egui::TextStyle::Body.resolve(ui.style()),
        ui.visuals().text_color(),
    );
}

fn show_ports_table(
    ui: &mut egui::Ui,
    remote: &mut RemoteConfig,
    snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    actions: &mut Vec<UiAction>,
) {
    egui::Grid::new(format!("ports_{}", remote.id))
        .num_columns(5)
        .striped(true)
        .spacing(PORT_TABLE_SPACING)
        .show(ui, |ui| {
            for port in &mut remote.ports {
                let key = TunnelKey {
                    remote_id: remote.id,
                    port_id: port.id,
                };
                let snapshot = snapshots.get(&key).cloned().unwrap_or_default();
                let can_edit = !snapshot.enabled;
                let row_height = ui.spacing().interact_size.y;

                if ui
                    .add_enabled_ui(can_edit, |ui| {
                        ui.add_sized(
                            [PORT_NUMBER_COLUMN_WIDTH, row_height],
                            egui::DragValue::new(&mut port.remote_port)
                                .range(1..=65535)
                                .speed(1.0),
                        )
                    })
                    .inner
                    .changed()
                {
                    actions.push(UiAction::Dirty);
                }

                if ui
                    .add_enabled_ui(can_edit, |ui| {
                        ui.add_sized(
                            [PORT_NUMBER_COLUMN_WIDTH, row_height],
                            egui::DragValue::new(&mut port.local_port)
                                .range(1..=65535)
                                .speed(1.0),
                        )
                    })
                    .inner
                    .changed()
                {
                    actions.push(UiAction::Dirty);
                }

                let mut enabled = snapshot.enabled;
                if ui
                    .add_sized(
                        [PORT_ENABLED_COLUMN_WIDTH, row_height],
                        egui::Checkbox::new(&mut enabled, ""),
                    )
                    .changed()
                {
                    actions.push(UiAction::TogglePort {
                        remote_id: remote.id,
                        port_id: port.id,
                        enable: enabled,
                    });
                }

                show_tunnel_status_cell(ui, &snapshot.status, PORT_STATUS_COLUMN_WIDTH);

                if ui
                    .add_enabled_ui(!snapshot.enabled, |ui| {
                        ui.add_sized(
                            [PORT_ACTION_COLUMN_WIDTH, row_height],
                            egui::Button::new("Remove"),
                        )
                    })
                    .inner
                    .clicked()
                {
                    actions.push(UiAction::RemovePort(remote.id, port.id));
                }
                ui.end_row();
            }
        });
}

fn status_dot(ui: &mut egui::Ui, color: Color32, label: &str) {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
    response.on_hover_text(label);
}

fn show_tunnel_status_cell(ui: &mut egui::Ui, status: &TunnelStatus, width: f32) {
    let row_height = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, row_height), Sense::hover());
    let (color, text, hover_text) = tunnel_status_view(status);

    ui.painter().with_clip_rect(rect).text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        text,
        egui::TextStyle::Body.resolve(ui.style()),
        color,
    );

    if let Some(hover_text) = hover_text {
        response.on_hover_text(hover_text);
    }
}

fn tunnel_status_view(status: &TunnelStatus) -> (Color32, &str, Option<&str>) {
    match status {
        TunnelStatus::Stopped => (Color32::from_gray(130), "stopped", None),
        TunnelStatus::Connecting => (Color32::from_rgb(0, 120, 170), "connecting", None),
        TunnelStatus::Running => (Color32::from_rgb(46, 125, 50), "running", None),
        TunnelStatus::PasswordRequired(message) => (
            Color32::from_rgb(170, 90, 0),
            "password required",
            Some(message.as_str()),
        ),
        TunnelStatus::Error(error) => {
            let text = short_error_status(error);
            let hover_text = (text != error.as_str()).then_some(error.as_str());
            (Color32::from_rgb(190, 60, 50), text, hover_text)
        }
    }
}

fn short_error_status(error: &str) -> &str {
    match error {
        "connection failed" | "disconnected" => error,
        _ if error.starts_with("local port ") && error.ends_with(" is already in use") => {
            "port in use"
        }
        _ => "error",
    }
}

fn non_empty(value: &str) -> Option<String> {
    if value.is_empty() {
        None
    } else {
        Some(value.to_owned())
    }
}

fn parse_optional_port(value: &str) -> Result<Option<u16>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }

    value
        .parse::<u16>()
        .map(Some)
        .map_err(|_| "SSH port must be between 1 and 65535.".to_owned())
        .and_then(|port| {
            if port == Some(0) {
                Err("SSH port must be between 1 and 65535.".to_owned())
            } else {
                Ok(port)
            }
        })
}
