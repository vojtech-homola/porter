use super::*;
impl PorterApp {
    pub(super) fn dialogs(
        &mut self,
        ctx: &egui::Context,
        snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    ) {
        if self.show_updates && !self.closing {
            let can_restart = self.can_restart(snapshots);
            let mut changed = false;
            dialog("Porter updates")
                .open(&mut self.show_updates)
                .show(ctx, |ui| {
                    if let Some(config) = &mut self.config {
                        changed = self.updater.ui(
                            ui,
                            &mut config.settings,
                            self.custom_config.as_deref(),
                            can_restart,
                        );
                    }
                });
            if changed {
                self.dirty();
            }
        }
        if let Some(editor) = &mut self.editor {
            match editor.show(ctx, &self.entries) {
                Some(false) => self.editor = None,
                Some(true) => {
                    let target = editor.target();
                    if let Err(e) = target {
                        editor.error = Some(e);
                    } else {
                        let target = target.unwrap();
                        let id = editor.remote_id;
                        let label = (!editor.label.trim().is_empty())
                            .then(|| editor.label.trim().to_owned());
                        if let Some(id) = id {
                            if snapshots.iter().any(|(k, s)| k.remote_id == id && s.active) {
                                editor.error =
                                    Some("Stop this remote's tunnels before editing".into());
                            } else {
                                let target_changed = self
                                    .config
                                    .as_ref()
                                    .and_then(|c| c.remotes.iter().find(|r| r.id == id))
                                    .is_some_and(|r| r.target != target);
                                if target_changed && !self.forget_password(id) {
                                    return;
                                }
                                self.clear_auth();
                                if let Some(r) = self
                                    .config
                                    .as_mut()
                                    .and_then(|c| c.remotes.iter_mut().find(|r| r.id == id))
                                {
                                    r.target = target;
                                    r.label = label;
                                }
                                self.editor = None;
                                self.dirty();
                            }
                        } else if let Some(config) = &mut self.config {
                            match config.allocate_remote() {
                                Ok(id) => {
                                    config.remotes.push(RemoteConfig {
                                        id,
                                        label,
                                        target,
                                        expanded: true,
                                        next_port_id: 1,
                                        ports: vec![],
                                        presets: vec![],
                                    });
                                    self.editor = None;
                                    self.dirty();
                                }
                                Err(e) => editor.error = Some(e),
                            }
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(editor) = &mut self.preset_editor {
            match editor.show(ctx) {
                Some(false) => self.preset_editor = None,
                Some(true) => {
                    let name = editor.name.trim().to_owned();
                    if name.is_empty() {
                        editor.error = Some("Enter a preset name".into());
                    } else {
                        let moved: HashSet<_> = editor
                            .ports
                            .iter()
                            .filter(|(_, _, checked)| *checked)
                            .map(|(id, ..)| *id)
                            .collect();
                        // Moved ports keep their IDs, so their running tunnels are unaffected.
                        if let Some(r) = self
                            .config
                            .as_mut()
                            .and_then(|c| c.remotes.iter_mut().find(|r| r.id == editor.remote_id))
                        {
                            let (ports, kept) = std::mem::take(&mut r.ports)
                                .into_iter()
                                .partition(|p| moved.contains(&p.id));
                            r.ports = kept;
                            r.presets.push(PresetConfig {
                                name,
                                file: None,
                                expanded: true,
                                ports,
                            });
                            r.expanded = true;
                            self.dirty();
                        }
                        self.preset_editor = None;
                    }
                }
                None => {}
            }
        }
        if let Some(key) = self.details {
            let mut open = true;
            egui::Window::new("Tunnel details")
                .open(&mut open)
                .default_width(460.0)
                .show(ctx, |ui| {
                    if let Some(s) = snapshots.get(&key) {
                        ui.horizontal(|ui| {
                            let color = ui::status_color(ui, s.status);
                            ui::status_pill(
                                ui,
                                ui::status_label(s.status),
                                color,
                                egui::Sense::hover(),
                            );
                            ui.weak(format!("Attempt {}", s.attempt.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Copy details").clicked() {
                                        ui.ctx().copy_text(format!(
                                            "{}\n{}\n{}",
                                            ui::status_label(s.status),
                                            s.failure
                                                .as_ref()
                                                .map(|f| f.message.as_str())
                                                .unwrap_or(""),
                                            s.diagnostics
                                        ));
                                    }
                                },
                            );
                        });
                        if let Some(e) = &s.endpoint {
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(format!("{}@{}:{}", e.user, e.host, e.port))
                                    .monospace(),
                            );
                        }
                        if let Some(f) = &s.failure {
                            ui.add_space(4.0);
                            theme::banner(ui, theme::palette(ui).error, |ui| {
                                ui.label(&f.message);
                            });
                        }
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(ui.visuals().code.bg_color)
                            .corner_radius(8)
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::ScrollArea::vertical()
                                    .max_height(300.0)
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(&s.diagnostics).monospace(),
                                            )
                                            .selectable(true),
                                        );
                                    });
                            });
                    } else {
                        ui.weak("No connection attempt yet.");
                    }
                });
            if !open {
                self.details = None;
            }
        }
        if let Some((subject, command)) = &self.ssh_command {
            let mut open = true;
            let mut close = false;
            dialog("SSH command")
                .open(&mut open)
                .default_width(460.0)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "Runs {subject} in a terminal until you press Ctrl+C."
                    ));
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(ui.visuals().code.bg_color)
                        .corner_radius(8)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(egui::RichText::new(command).monospace())
                                    .selectable(true),
                            );
                        });
                    buttons(ui, |ui| {
                        if ui.add(theme::primary(ui, "Copy command")).clicked() {
                            ui.ctx().copy_text(command.clone());
                        }
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                });
            if !open || close {
                self.ssh_command = None;
            }
        }
        if let Some(id) = self.confirm_remove {
            dialog("Remove active remote?").show(ctx, |ui| {
                ui.label("This stops all tunnels for the remote before deleting its saved configuration.");
                buttons(ui, |ui| {
                    if ui.add(theme::danger(ui, "Stop tunnels and remove")).clicked() {
                        self.remove_remote(id);
                        self.confirm_remove = None;
                    }
                    if ui.button("Cancel removal").clicked() {
                        self.confirm_remove = None;
                    }
                });
            });
        }
        if self.reset_confirm {
            dialog("Reset configuration?").show(ctx, |ui| {
                ui.label("The original file will be preserved as a recovery backup. All saved remotes will be cleared.");
                buttons(ui, |ui| {
                    if ui.add(theme::danger(ui, "Preserve original and reset")).clicked() {
                        self.storage_action(StoreCommand::Reset);
                        self.reset_confirm = false;
                    }
                    if ui.button("Cancel reset").clicked() {
                        self.reset_confirm = false;
                    }
                });
            });
        }
        let selected = snapshots
            .iter()
            .filter(|(k, s)| s.prompt.is_some() && !self.removing.contains(&k.remote_id))
            .min_by_key(|(k, _)| (k.remote_id.get(), k.port_id.get()));
        if let Some((key, s)) = selected {
            let prompt = s.prompt.as_ref().unwrap();
            let identity = (*key, s.attempt, prompt.id);
            if self.auth_key != Some(identity) {
                self.clear_auth();
                self.auth_key = Some(identity);
            }
            let mut open = true;
            let mut answer = None;
            let mut cancel = false;
            dialog(if prompt.kind == PromptKind::Password {
                "SSH password"
            } else {
                "Review SSH host fingerprint"
            })
            .id(egui::Id::unique(("auth", key, s.attempt.0, prompt.id)))
            .open(&mut open)
            .show(ctx, |ui| {
                if let Some(endpoint) = &s.endpoint {
                    ui.strong(format!(
                        "Connecting to {}@{}:{}",
                        endpoint.user, endpoint.host, endpoint.port
                    ));
                    ui.add_space(4.0);
                }
                if prompt.kind == PromptKind::Password {
                    ui.label(&prompt.message);
                    ui.add_space(4.0);
                    ui::field(ui, "Password", &mut self.password, true);
                } else {
                    egui::Frame::new()
                        .fill(ui.visuals().code.bg_color)
                        .corner_radius(8)
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(egui::RichText::new(&prompt.message).monospace());
                        });
                    ui.add_space(4.0);
                    theme::banner(ui, theme::palette(ui).warning, |ui| {
                        ui.label(
                            "Verify this fingerprint using a trusted source before accepting.",
                        );
                    });
                }
                buttons(ui, |ui| {
                    if prompt.kind == PromptKind::Password {
                        if ui.add(theme::primary(ui, "Submit password")).clicked() {
                            answer = Some(Secret::take(&mut self.password));
                        }
                    } else if ui.add(theme::primary(ui, "Accept fingerprint")).clicked() {
                        answer = Some(Secret::from_bytes(b"yes".to_vec()));
                    }
                    if ui.button("Cancel connection").clicked() {
                        cancel = true;
                    }
                });
            });
            if answer.is_some() || cancel || !open {
                self.send(SupervisorCommand::Answer {
                    key: *key,
                    attempt: s.attempt,
                    prompt_id: prompt.id,
                    answer,
                });
                self.clear_auth();
            }
        } else {
            self.clear_auth();
        }
        if self.closing && self.persistence.error.is_some() {
            dialog("Unsaved configuration").show(ctx, |ui| {
                theme::banner(ui, theme::palette(ui).error, |ui| {
                    ui.label(self.persistence.error.as_deref().unwrap_or_default());
                });
                buttons(ui, |ui| {
                    if ui.add(theme::primary(ui, "Retry saving")).clicked() {
                        self.persistence.error = None;
                        self.save();
                    }
                    if ui.button("Exit without saving").clicked() {
                        self.force_exit = true;
                    }
                    if ui.button("Keep Porter open").clicked() {
                        self.closing = false;
                    }
                });
            });
        }
    }
}
/// A fixed-width, centered dialog window.
fn dialog(title: &str) -> egui::Window<'_> {
    egui::Window::new(title)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
}
/// A right-aligned row of dialog buttons, primary action first.
fn buttons(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(12.0);
    // The row keeps the right-to-left layout from taking the window's full height.
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add);
    });
}
