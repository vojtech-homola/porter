use super::*;
impl PorterApp {
    pub(super) fn dialogs(
        &mut self,
        ctx: &egui::Context,
        snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    ) {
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
        if let Some(key) = self.details {
            let mut open = true;
            egui::Window::new("Tunnel details")
                .open(&mut open)
                .show(ctx, |ui| {
                    if let Some(s) = snapshots.get(&key) {
                        ui.label(format!(
                            "Attempt {} · {}",
                            s.attempt.0,
                            ui::status_label(s.status)
                        ));
                        if let Some(e) = &s.endpoint {
                            ui.label(format!("{}@{}:{}", e.user, e.host, e.port));
                        }
                        if let Some(f) = &s.failure {
                            ui.label(&f.message);
                        }
                        if ui.button("Copy details").clicked() {
                            ui.ctx().copy_text(format!(
                                "{}\n{}\n{}",
                                ui::status_label(s.status),
                                s.failure.as_ref().map(|f| f.message.as_str()).unwrap_or(""),
                                s.diagnostics
                            ));
                        }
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
                    } else {
                        ui.label("No connection attempt yet.");
                    }
                });
            if !open {
                self.details = None;
            }
        }
        if let Some(id) = self.confirm_remove {
            egui::Window::new("Remove active remote?").collapsible(false).show(ctx,|ui|{
                ui.label("This stops all tunnels for the remote before deleting its saved configuration.");
                if ui.button("Stop tunnels and remove").clicked(){self.remove_remote(id);self.confirm_remove=None;}
                if ui.button("Cancel removal").clicked(){self.confirm_remove=None;}
            });
        }
        if self.reset_confirm {
            egui::Window::new("Reset configuration?").collapsible(false).show(ctx,|ui|{
                ui.label("The original file will be preserved as a recovery backup. All saved remotes will be cleared.");
                if ui.button("Preserve original and reset").clicked(){self.storage_action(StoreCommand::Reset);self.reset_confirm=false;}
                if ui.button("Cancel reset").clicked(){self.reset_confirm=false;}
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
            egui::Window::new(if prompt.kind == PromptKind::Password {
                "SSH password"
            } else {
                "Review SSH host fingerprint"
            })
            .id(egui::Id::new(("auth", key, s.attempt.0, prompt.id)))
            .open(&mut open)
            .collapsible(false)
            .show(ctx, |ui| {
                if let Some(endpoint) = &s.endpoint {
                    ui.strong(format!(
                        "Connecting to {}@{}:{}",
                        endpoint.user, endpoint.host, endpoint.port
                    ));
                }
                ui.label(&prompt.message);
                if prompt.kind == PromptKind::Password {
                    ui::field(ui, "Password", &mut self.password, true);
                    if ui.button("Submit password").clicked() {
                        answer = Some(Secret::take(&mut self.password));
                    }
                } else {
                    ui.label("Verify this fingerprint using a trusted source before accepting.");
                    if ui.button("Accept fingerprint").clicked() {
                        answer = Some(Secret::from_bytes(b"yes".to_vec()));
                    }
                }
                if ui.button("Cancel connection").clicked() {
                    cancel = true;
                }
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
            egui::Window::new("Unsaved configuration")
                .collapsible(false)
                .show(ctx, |ui| {
                    ui.label(self.persistence.error.as_deref().unwrap_or_default());
                    if ui.button("Retry saving").clicked() {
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
        }
    }
}
