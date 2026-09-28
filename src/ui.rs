use eframe::egui::{self, Color32, RichText};
use porter::{config::*, tunnel::*};
use std::collections::HashMap;
fn button(ui: &mut egui::Ui, label: &str, context: &str, enabled: bool) -> egui::Response {
    let response = ui.add_enabled(enabled, egui::Button::new(label));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            enabled,
            format!("{label}: {context}"),
        )
    });
    response
}
pub fn error_color(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::LIGHT_RED
    } else {
        Color32::from_rgb(170, 20, 20)
    }
}
pub fn status_label(status: TunnelStatus) -> &'static str {
    match status {
        TunnelStatus::Stopped => "Stopped",
        TunnelStatus::Connecting => "Connecting",
        TunnelStatus::AwaitingUser => "Authentication",
        TunnelStatus::Listening => "Forwarding",
        TunnelStatus::Stopping => "Stopping",
        TunnelStatus::Failed => "Failed",
        TunnelStatus::ReconnectWaiting => "Retry pending",
    }
}
pub enum Action {
    Dirty,
    AddPort(RemoteId),
    Edit(RemoteId),
    RemoveRemote(RemoteId),
    RemovePort(TunnelKey),
    Start(TunnelKey),
    Stop(TunnelKey),
    Forget(RemoteId),
    Details(TunnelKey),
}
// Fixed cells keep the headings and all remote groups aligned.
fn cell<R>(ui: &mut egui::Ui, width: f32, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            contents(ui)
        },
    )
    .inner
}

pub fn remote_rows(
    ui: &mut egui::Ui,
    config: &mut AppConfig,
    snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
) -> Vec<Action> {
    let mut actions = vec![];
    if config.remotes.is_empty() {
        ui.label("No remotes yet. Add a remote to get started.");
        return actions;
    }
    let frame = egui::Frame::group(ui.style());
    let inset = frame.total_margin().left;
    let width = ui.available_width() - 2.0 * inset;
    let service_width = (width - 84.0 * 3.0 - 145.0 - 64.0 - 28.0 - 12.0 * 6.0).max(90.0);
    let widths = [84.0, 84.0, service_width, 145.0, 64.0, 84.0, 28.0];
    let headers = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.add_space(inset);
            let remote = cell(ui, widths[0], |ui| ui.weak("Remote port")).id;
            let local = cell(ui, widths[1], |ui| ui.weak("Local port")).id;
            let service = cell(ui, widths[2], |ui| ui.weak("Service")).id;
            cell(ui, widths[3], |ui| ui.weak("Status"));
            [remote, local, service]
        })
        .inner;
    ui.add_space(2.0);
    for remote in &mut config.remotes {
        let name = remote.display_name();
        let active = remote.ports.iter().any(|p| {
            snapshots
                .get(&TunnelKey {
                    remote_id: remote.id,
                    port_id: p.id,
                })
                .is_some_and(|s| s.active)
        });
        ui.push_id(remote.id, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    let expanded = if remote.expanded { "Collapse" } else { "Expand" };
                    let response = ui.small_button(if remote.expanded { "v" } else { ">" });
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{expanded}: {name}")));
                    if response.on_hover_text(expanded).clicked() { remote.expanded = !remote.expanded; actions.push(Action::Dirty); }
                    let title_width = (ui.available_width() - 110.0).max(40.0);
                    cell(ui, title_width, |ui| ui.add(egui::Label::new(RichText::new(&name).strong()).truncate()))
                        .on_hover_text(format!("{name}\n{}", remote.target.hint()));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let menu = ui.menu_button("…", |ui| {
                            if button(ui, "Edit remote", &name, !active).clicked() { actions.push(Action::Edit(remote.id)); ui.close(); }
                            if button(ui, "Forget password", &name, true).clicked() { actions.push(Action::Forget(remote.id)); ui.close(); }
                            ui.separator();
                            if button(ui, "Remove remote", &name, true).clicked() { actions.push(Action::RemoveRemote(remote.id)); ui.close(); }
                        });
                        menu.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Remote options: {name}")));
                        menu.response.on_hover_text("Remote options");
                        if button(ui, "Add port", &name, true).clicked() { actions.push(Action::AddPort(remote.id)); }
                    });
                });
                if remote.expanded {
                    if remote.ports.is_empty() { ui.weak("No ports yet."); }
                    egui::Grid::new("ports").num_columns(7).min_col_width(0.0).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
                        for port in &mut remote.ports {
                            let key = TunnelKey { remote_id: remote.id, port_id: port.id };
                            let snapshot = snapshots.get(&key).cloned().unwrap_or_default();
                            let context = format!("{name}, local port {}", port.local_port);
                            for (column, value) in [&mut port.remote_port, &mut port.local_port].into_iter().enumerate() {
                                cell(ui, widths[column], |ui| ui.push_id((port.id, column), |ui| {
                                    if ui.add_enabled(!snapshot.active, egui::DragValue::new(value).range(1..=65535).speed(1.0))
                                        .labelled_by(headers[column]).changed() { actions.push(Action::Dirty); }
                                }));
                            }
                            cell(ui, widths[2], |ui| ui.push_id((port.id, "label"), |ui| {
                                let mut value = port.label.clone().unwrap_or_default();
                                if ui.add(egui::TextEdit::singleline(&mut value).desired_width(service_width).hint_text("—").frame(egui::Frame::NONE))
                                    .labelled_by(headers[2]).on_hover_text("Edit service label").changed() {
                                    port.label = (!value.is_empty()).then_some(value); actions.push(Action::Dirty);
                                }
                            }));
                            cell(ui, widths[3], |ui| {
                                let status = status_label(snapshot.status);
                                let color = match snapshot.status {
                                    TunnelStatus::Stopped => ui.visuals().weak_text_color(),
                                    TunnelStatus::Listening => if ui.visuals().dark_mode { Color32::LIGHT_GREEN } else { Color32::from_rgb(15,110,35) },
                                    TunnelStatus::Failed => error_color(ui),
                                    _ => ui.visuals().text_color(),
                                };
                                let status = snapshot.retry_in.map(|seconds| format!("Retry {}/5 · {seconds}s", snapshot.retry_count)).unwrap_or_else(|| status.into());
                                let response = ui.add(egui::Button::new(RichText::new(&status).color(color)).frame(false));
                                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{context}: {status}. Open details")));
                                let detail = snapshot.failure.as_ref().map(|f| f.message.as_str()).unwrap_or(
                                    if snapshot.status == TunnelStatus::Listening {
                                        "Tunnel is ready. Remote service availability isn’t checked."
                                    } else {
                                        "View tunnel details."
                                    });
                                if response.on_hover_text(detail).clicked() { actions.push(Action::Details(key)); }
                            });
                            cell(ui, widths[4], |ui| {
                                if snapshot.active {
                                    if button(ui, "Stop", &context, true).clicked() { actions.push(Action::Stop(key)); }
                                } else if button(ui, if snapshot.status == TunnelStatus::Failed { "Retry" } else { "Start" }, &context, true).clicked() { actions.push(Action::Start(key)); }
                            });
                            cell(ui, widths[5], |ui| ui.push_id((port.id, "remove"), |ui| {
                                if button(ui, "Remove port", &context, !snapshot.active).clicked() { actions.push(Action::RemovePort(key)); }
                            }));
                            cell(ui, widths[6], |ui| ui.push_id((port.id, "options"), |ui| {
                                let menu = ui.menu_button("…", |ui| {
                                    if snapshot.status == TunnelStatus::ReconnectWaiting && button(ui, "Retry now", &context, true).clicked() { actions.push(Action::Start(key)); ui.close(); }
                                    if button(ui, "Details", &context, true).clicked() { actions.push(Action::Details(key)); ui.close(); }
                                    if button(ui, "Copy local address", &context, true).clicked() { ui.ctx().copy_text(format!("127.0.0.1:{}", port.local_port)); ui.close(); }
                                    if ui.add_enabled(!snapshot.active, egui::Checkbox::new(&mut port.auto_reconnect, "Auto reconnect")).changed() { actions.push(Action::Dirty); }

                                });
                                menu.response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("Port options: {context}")));
                                menu.response.on_hover_text("Port options");
                            }));
                            ui.end_row();
                        }
                    });
                }
            });
        });
        ui.add_space(8.0);
    }
    actions
}
pub struct RemoteEditor {
    pub remote_id: Option<RemoteId>,
    pub label: String,
    pub alias_mode: bool,
    pub alias: String,
    pub host: String,
    pub username: String,
    pub ssh_port: String,
    pub error: Option<String>,
}
impl Default for RemoteEditor {
    fn default() -> Self {
        Self {
            remote_id: None,
            label: String::new(),
            alias_mode: true,
            alias: String::new(),
            host: String::new(),
            username: String::new(),
            ssh_port: String::new(),
            error: None,
        }
    }
}
impl RemoteEditor {
    pub fn from_remote(remote: &RemoteConfig) -> Self {
        let mut editor = Self {
            remote_id: Some(remote.id),
            label: remote.label.clone().unwrap_or_default(),
            ..Default::default()
        };
        match &remote.target {
            SshTarget::Config { alias, .. } => {
                editor.alias_mode = true;
                editor.alias = alias.clone();
            }
            SshTarget::Custom {
                host,
                username,
                port,
            } => {
                editor.alias_mode = false;
                editor.host = host.clone();
                editor.username = username.clone().unwrap_or_default();
                editor.ssh_port = port.map(|p| p.to_string()).unwrap_or_default();
            }
        }
        editor
    }
    pub fn target(&self) -> Result<SshTarget, String> {
        let target = if self.alias_mode {
            SshTarget::Config {
                alias: self.alias.trim().into(),
                host_name: None,
            }
        } else {
            SshTarget::Custom {
                host: self.host.trim().into(),
                username: (!self.username.trim().is_empty()).then(|| self.username.trim().into()),
                port: if self.ssh_port.trim().is_empty() {
                    None
                } else {
                    Some(
                        self.ssh_port
                            .trim()
                            .parse::<u16>()
                            .map_err(|_| "SSH port must be between 1 and 65535")?,
                    )
                },
            }
        };
        target.validate()?;
        Ok(target)
    }
    /// Returns Some(true) for Save, Some(false) for Cancel.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        entries: &[porter::ssh_config::SshHostEntry],
    ) -> Option<bool> {
        let mut open = true;
        let mut result = None;
        let editing = self.remote_id.is_some();
        egui::Window::new(if editing { "Edit remote" } else { "Add remote" })
            .id(egui::Id::new("remote_editor"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(330.0);
                ui.horizontal(|ui| {
                    let alias = ui.radio_value(&mut self.alias_mode, true, "SSH alias");
                    let custom = ui.radio_value(&mut self.alias_mode, false, "Custom host");
                    if alias.changed() || custom.changed() {
                        self.error = None;
                    }
                });
                ui.add_space(8.0);
                egui::Grid::new("remote_fields")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        if self.alias_mode {
                            let label = ui.label("Alias");
                            ui.horizontal(|ui| {
                                let has_choices = !entries.is_empty();
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.alias)
                                        .desired_width(if has_choices { 218.0 } else { 250.0 }),
                                )
                                .labelled_by(label.id);
                                if has_choices {
                                    let picker = egui::ComboBox::from_id_salt("alias_picker")
                                        .selected_text("")
                                        .width(24.0)
                                        .show_ui(ui, |ui| {
                                            for entry in entries {
                                                ui.selectable_value(
                                                    &mut self.alias,
                                                    entry.alias.clone(),
                                                    &entry.alias,
                                                );
                                            }
                                        });
                                    picker.response.widget_info(|| {
                                        egui::WidgetInfo::labeled(
                                            egui::WidgetType::ComboBox,
                                            true,
                                            "Choose SSH alias",
                                        )
                                    });
                                    picker.response.on_hover_text("Choose SSH alias");
                                }
                            });
                            ui.end_row();
                        } else {
                            editor_field(ui, "Host", &mut self.host, "");
                            editor_field(ui, "Username", &mut self.username, "Optional");
                            editor_field(ui, "SSH port", &mut self.ssh_port, "Default");
                        }
                        editor_field(ui, "Label", &mut self.label, "Optional");
                    });
                if let Some(error) = &self.error {
                    ui.colored_label(error_color(ui), error);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(if editing { "Save" } else { "Add" }).clicked() {
                            result = Some(true);
                        }
                        if ui.button("Cancel").clicked() {
                            result = Some(false);
                        }
                    });
                });
            });
        if !open {
            result = Some(false);
        }
        result
    }
}
fn editor_field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    let label = ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .desired_width(250.0)
            .hint_text(hint),
    )
    .labelled_by(label.id);
    ui.end_row();
}
pub fn field(ui: &mut egui::Ui, label: &str, value: &mut String, password: bool) {
    ui.horizontal(|ui| {
        let label = ui.label(label);
        let mut output = egui::TextEdit::singleline(value)
            .password(password)
            .desired_width(250.0)
            .show(ui);
        output.response.response.clone().labelled_by(label.id);
        if password {
            // egui's normal undo history owns plaintext strings, even for password fields.
            // Do not retain them across frames or after the dialog is canceled.
            output.state.clear_undoer();
            output.state.store(ui.ctx(), output.response.id);
        }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_build_exposes_contextual_controls_and_status() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut config = AppConfig {
            next_remote_id: 2,
            remotes: vec![RemoteConfig {
                id: RemoteId::new(1).unwrap(),
                label: Some("Example".into()),
                target: SshTarget::Config {
                    alias: "test".into(),
                    host_name: None,
                },
                expanded: true,
                next_port_id: 2,
                ports: vec![PortConfig::new(PortId::new(1).unwrap())],
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            remote_rows(ui, &mut config, &HashMap::new());
        });
        // Headless tests do not upload textures to a renderer.
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .expect("Accessibility must be enabled without inspection");
        let labels: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| node.label())
            .collect();
        assert!(
            labels
                .iter()
                .any(|label| label.contains("Start: Example, local port 8080"))
        );
        for field in ["Remote port", "Local port"] {
            let label_ids: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, n)| n.value() == Some(field))
                .map(|(id, _)| *id)
                .collect();
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.labelled_by().iter().any(|id| label_ids.contains(id))),
                "Field must be labelled by its accessible label"
            );
        }
        assert!(tree.nodes.iter().any(|(_, n)| {
            n.label()
                .or(n.value())
                .is_some_and(|v| v.contains("Stopped"))
        }));
    }
    #[test]
    fn editor_validates_separate_fields() {
        let mut editor = RemoteEditor {
            alias_mode: false,
            host: "u@host".into(),
            ..Default::default()
        };
        assert!(editor.target().is_err());
        editor.host = "::1".into();
        editor.username = "u".into();
        assert!(editor.target().is_ok());
        let remote = RemoteConfig {
            id: RemoteId::new(1).unwrap(),
            label: None,
            target: editor.target().unwrap(),
            expanded: true,
            next_port_id: 1,
            ports: vec![],
        };
        // Opening an existing custom target must preserve its mode and identity.
        assert_eq!(
            RemoteEditor::from_remote(&remote).target().unwrap(),
            remote.target
        );
        editor.ssh_port = "0".into();
        assert!(editor.target().is_err());
    }
    #[test]
    fn password_is_not_exposed_in_accessibility_values() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut secret = "  fixture secret  ".to_owned();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            field(ui, "Password", &mut secret, true)
        });
        // Headless tests do not upload textures to a renderer.
        output.textures_delta.clear();
        let tree = output.platform_output.accesskit_update.unwrap();
        assert!(
            tree.nodes
                .iter()
                .all(|(_, n)| !n.value().unwrap_or_default().contains("fixture secret"))
        );
    }
}
