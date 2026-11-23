use crate::theme;
use eframe::egui::{self, Color32, RichText, vec2};
use porter::{config::*, preset::Blocks, tunnel::*};
use std::collections::HashMap;
fn button(ui: &mut egui::Ui, label: &str, context: &str, enabled: bool) -> egui::Response {
    labeled(ui, egui::Button::new(label), label, context, enabled)
}
/// Adds a button whose accessible name carries its row context.
fn labeled(
    ui: &mut egui::Ui,
    button: egui::Button,
    label: &str,
    context: &str,
    enabled: bool,
) -> egui::Response {
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{label}: {context}"))
    });
    response
}
fn icon_button(
    ui: &mut egui::Ui,
    icon: impl Into<egui::WidgetText>,
    label: &str,
    hover: &str,
    context: &str,
    enabled: bool,
) -> egui::Response {
    let icon = egui::Button::new(icon)
        .frame_when_inactive(false)
        .min_size(vec2(26.0, 24.0));
    ui.spacing_mut().button_padding.x = 4.0;
    labeled(ui, icon, label, context, enabled)
        .on_hover_text(hover)
        .on_disabled_hover_text(hover)
}
/// A frameless "⋯" button that opens a menu.
fn options_menu(
    ui: &mut egui::Ui,
    label: String,
    hover: &str,
    contents: impl FnOnce(&mut egui::Ui),
) {
    let dots = egui::Button::new("")
        .frame_when_inactive(false)
        .min_size(vec2(26.0, 24.0));
    let (response, _) = egui::containers::menu::MenuButton::from_button(dots).ui(ui, contents);
    let color = ui.style().interact(&response).fg_stroke.color;
    for dx in [-5.0, 0.0, 5.0] {
        ui.painter()
            .circle_filled(response.rect.center() + vec2(dx, 0.0), 1.6, color);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    response.on_hover_text(hover);
}
/// A tinted chip with a bold arrow pointing to the side where clients connect; each
/// direction has its own color so rows read at a glance, even while the tunnel runs.
fn direction_button(
    ui: &mut egui::Ui,
    direction: Forward,
    label: &str,
    hover: &str,
    context: &str,
    enabled: bool,
) -> egui::Response {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 24.0), egui::Sense::hover());
    // The remote port field leaves 8 points free on its right; center the chip between
    // the two port fields rather than in its own column.
    let rect = rect.translate(vec2(-4.0, 0.0));
    let response = ui.interact(rect, ui.scope_id().with("direction"), egui::Sense::click());
    let palette = theme::palette(ui);
    let (color, sign) = match direction {
        Forward::Local => (palette.accent_text, 1.0),
        Forward::Remote => (palette.warning, -1.0),
    };
    let tint = if enabled && response.hovered() {
        0.32
    } else {
        0.18
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 5, color.gamma_multiply(tint));
    let stroke = egui::Stroke::new(2.0, color);
    let c = rect.center();
    let tip = c + vec2(6.0 * sign, 0.0);
    painter.line_segment([c - vec2(6.0 * sign, 0.0), tip], stroke);
    painter.line(
        vec![
            tip + vec2(-4.5 * sign, -4.5),
            tip,
            tip + vec2(-4.5 * sign, 4.5),
        ],
        stroke,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{label}: {context}"))
    });
    let response = response.on_hover_text(hover);
    if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response.on_hover_cursor(egui::CursorIcon::NotAllowed)
    }
}
/// A rotating chevron for expanding and collapsing a remote.
fn chevron(ui: &mut egui::Ui, expanded: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::click());
    let openness = ui.ctx().animate_bool(response.id, expanded);
    let visuals = ui.style().interact(&response);
    if response.hovered() {
        ui.painter().rect_filled(rect, 5, visuals.weak_bg_fill);
    }
    let rotation = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-2.0, -4.0), vec2(2.5, 0.0), vec2(-2.0, 4.0)]
        .map(|p| rect.center() + rotation * p)
        .to_vec();
    ui.painter()
        .line(points, egui::Stroke::new(1.6, visuals.fg_stroke.color));
    response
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
pub fn status_color(ui: &egui::Ui, status: TunnelStatus) -> Color32 {
    let palette = theme::palette(ui);
    match status {
        TunnelStatus::Stopped => ui.visuals().weak_text_color(),
        TunnelStatus::Listening => palette.success,
        TunnelStatus::Failed => palette.error,
        TunnelStatus::AwaitingUser => palette.accent,
        TunnelStatus::Connecting | TunnelStatus::Stopping | TunnelStatus::ReconnectWaiting => {
            palette.warning
        }
    }
}
/// A tinted pill with a status dot.
pub fn status_pill(
    ui: &mut egui::Ui,
    text: &str,
    color: Color32,
    sense: egui::Sense,
) -> egui::Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.into(), egui::FontId::proportional(12.5), color);
    let size = vec2(galley.size().x + 28.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    if ui.is_rect_visible(rect) {
        let tint = if response.hovered() { 0.26 } else { 0.14 };
        let painter = ui.painter();
        painter.rect_filled(rect, 11, color.gamma_multiply(tint));
        painter.circle_filled(rect.left_center() + vec2(11.0, 0.0), 3.5, color);
        let text_pos = rect.left_center() + vec2(19.0, -galley.size().y / 2.0);
        painter.galley(text_pos, galley, color);
    }
    response
}
pub enum Action {
    Dirty,
    /// Adds a port to the remote, or to its preset at the given index.
    AddPort(RemoteId, Option<usize>),
    Edit(RemoteId),
    RemoveRemote(RemoteId),
    RemovePort(TunnelKey),
    /// Moves a port into the remote's own ports or a preset, before the port at `index`
    /// there; an index past the end appends.
    MovePort {
        key: TunnelKey,
        preset: Option<usize>,
        index: usize,
    },
    Start(TunnelKey),
    Stop(TunnelKey),
    Forget(RemoteId),
    Details(TunnelKey),
    NewPreset(RemoteId),
    LoadPreset(RemoteId),
    /// Saves to the preset's file; `true` always asks for a file.
    SavePreset(RemoteId, usize, bool),
    RemovePreset(RemoteId, usize),
    StartPreset(RemoteId, usize),
    StopPreset(RemoteId, usize),
    /// Shows the terminal command equivalent to running the whole preset.
    PresetCommand(RemoteId, usize),
    /// Shows the terminal command equivalent to running one port.
    PortCommand(TunnelKey),
    /// Shows the terminal command for every port of a remote, presets included.
    RemoteCommand(RemoteId),
}
/// What every port row needs besides the port itself.
struct Rows<'a> {
    widths: [f32; 8],
    /// Heading ids that label the remote port, local port, and service fields.
    headers: [egui::Id; 3],
    snapshots: &'a HashMap<TunnelKey, TunnelSnapshot>,
    blocks: &'a Blocks,
}
/// The port list being drawn: the remote's own ports or one of its presets.
#[derive(Clone, Copy)]
struct Group<'a> {
    remote_id: RemoteId,
    preset: Option<usize>,
    /// Names the rows in accessible labels.
    context: &'a str,
    /// The remote's preset names, for moving a port between groups.
    presets: &'a [String],
}
/// The drag-and-drop payload of a port's drag handle.
struct DraggedPort(TunnelKey);
fn dragged_port(ctx: &egui::Context, remote_id: RemoteId) -> Option<TunnelKey> {
    egui::DragAndDrop::payload::<DraggedPort>(ctx)
        .map(|d| d.0)
        .filter(|key| key.remote_id == remote_id)
}
const ROW_HEIGHT: f32 = 30.0;
const GAP: f32 = 8.0;
const HANDLE: f32 = 14.0;
// Fixed cells keep the headings and all remote groups aligned.
fn cell<R>(ui: &mut egui::Ui, width: f32, contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.allocate_ui_with_layout(
        vec2(width, ROW_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            contents(ui)
        },
    )
    .inner
}
fn card(ui: &egui::Ui) -> egui::Frame {
    let palette = theme::palette(ui);
    egui::Frame::new()
        .fill(palette.card)
        .stroke(egui::Stroke::new(1.0, palette.card_stroke))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 8))
}

pub fn remote_rows(
    ui: &mut egui::Ui,
    config: &mut AppConfig,
    snapshots: &HashMap<TunnelKey, TunnelSnapshot>,
    blocks: &Blocks,
) -> Vec<Action> {
    let mut actions = vec![];
    if config.remotes.is_empty() {
        ui.add_space(72.0);
        ui.vertical_centered(|ui| {
            ui.weak("No remotes yet. Add a remote to get started.");
        });
        return actions;
    }
    let frame = card(ui);
    let inset = frame.total_margin().left;
    let width = ui.available_width() - 2.0 * inset;
    // Drag handle, remote port, arrow, local port, service, status, start/stop, remove, options.
    let fixed = HANDLE + 76.0 + 26.0 + 76.0 + 150.0 + 68.0 + 26.0 + 26.0 + GAP * 8.0;
    let service_width = (width - fixed).max(90.0);
    let widths = [76.0, 26.0, 76.0, service_width, 150.0, 68.0, 26.0, 26.0];
    let headers = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            ui.add_space(inset + HANDLE + GAP);
            let heading = |ui: &mut egui::Ui, width: f32, text: &str| {
                ui.allocate_ui_with_layout(
                    vec2(width, 18.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_width(width);
                        ui.label(RichText::new(text).size(12.0).weak())
                    },
                )
                .inner
                .id
            };
            let remote = heading(ui, widths[0], "Remote port");
            ui.add_space(widths[1] + GAP);
            let local = heading(ui, widths[2], "Local port");
            let service = heading(ui, widths[3], "Service");
            heading(ui, widths[4], "Status");
            [remote, local, service]
        })
        .inner;
    let rows = Rows {
        widths,
        headers,
        snapshots,
        blocks,
    };
    ui.add_space(2.0);
    for remote in &mut config.remotes {
        let name = remote.display_name();
        let active = remote
            .all_ports()
            .filter(|p| {
                snapshots
                    .get(&TunnelKey {
                        remote_id: remote.id,
                        port_id: p.id,
                    })
                    .is_some_and(|s| s.active)
            })
            .count();
        ui.push_id(remote.id, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(width);
                let header = ui
                    .horizontal(|ui| {
                        ui.set_min_height(ROW_HEIGHT);
                        let expanded = if remote.expanded {
                            "Collapse"
                        } else {
                            "Expand"
                        };
                        let response = chevron(ui, remote.expanded);
                        response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::Button,
                                true,
                                format!("{expanded}: {name}"),
                            )
                        });
                        if response.on_hover_text(expanded).clicked() {
                            remote.expanded = !remote.expanded;
                            actions.push(Action::Dirty);
                        }
                        let title_width = (ui.available_width() - 210.0).max(40.0);
                        // The target line only adds information when a label replaces it as the title.
                        let hint = remote.label().map(|_| remote.target.hint());
                        cell(ui, title_width, |ui| {
                            let title = ui.add(
                                egui::Label::new(RichText::new(&name).strong().size(14.5))
                                    .truncate(),
                            );
                            if let Some(hint) = &hint {
                                ui.add(
                                    egui::Label::new(RichText::new(hint).size(12.0).weak())
                                        .truncate(),
                                );
                            }
                            title
                        })
                        .on_hover_text(
                            hint.map_or_else(|| name.clone(), |hint| format!("{name}\n{hint}")),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            options_menu(
                                ui,
                                format!("Remote options: {name}"),
                                "Remote options",
                                |ui| {
                                    if button(ui, "Edit remote", &name, active == 0).clicked() {
                                        actions.push(Action::Edit(remote.id));
                                        ui.close();
                                    }
                                    if button(ui, "Forget password", &name, true).clicked() {
                                        actions.push(Action::Forget(remote.id));
                                        ui.close();
                                    }
                                    let command = button(
                                        ui,
                                        "Show SSH command",
                                        &name,
                                        remote.all_ports().next().is_some(),
                                    )
                                    .on_disabled_hover_text("The remote has no ports.");
                                    if command.clicked() {
                                        actions.push(Action::RemoteCommand(remote.id));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if button(ui, "New preset…", &name, true).clicked() {
                                        actions.push(Action::NewPreset(remote.id));
                                        ui.close();
                                    }
                                    if button(ui, "Load preset…", &name, true).clicked() {
                                        actions.push(Action::LoadPreset(remote.id));
                                        ui.close();
                                    }
                                    ui.separator();
                                    if button(ui, "Remove remote", &name, true).clicked() {
                                        actions.push(Action::RemoveRemote(remote.id));
                                        ui.close();
                                    }
                                },
                            );
                            let add = egui::Button::new("+ Add port").frame_when_inactive(false);
                            if labeled(ui, add, "Add port", &name, true).clicked() {
                                actions.push(Action::AddPort(remote.id, None));
                            }
                            if active > 0 {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(format!("{active} active"))
                                        .size(12.0)
                                        .color(theme::palette(ui).success),
                                );
                            }
                        });
                    })
                    .response
                    .rect;
                if remote.expanded {
                    if remote.ports.is_empty() && remote.presets.is_empty() {
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.add_space(30.0);
                            ui.weak("No ports yet.");
                        });
                        ui.add_space(4.0);
                    }
                    let presets: Vec<_> = remote.presets.iter().map(|p| p.name.clone()).collect();
                    let group = Group {
                        remote_id: remote.id,
                        preset: None,
                        context: &name,
                        presets: &presets,
                    };
                    // The header takes drops too, so a port can leave its preset even when the
                    // remote has no ports of its own.
                    let (zone, ranges) = if remote.ports.is_empty() {
                        (header, vec![])
                    } else {
                        let (rect, ranges) =
                            port_grid(ui, &rows, &group, &mut remote.ports, &mut actions);
                        (header.union(rect).expand2(vec2(0.0, 3.0)), ranges)
                    };
                    drop_target(ui, zone, &ranges, &group, &mut actions);
                    for (index, preset) in remote.presets.iter_mut().enumerate() {
                        ui.push_id(("preset", index), |ui| {
                            preset_section(ui, &rows, &group, index, preset, &mut actions)
                        });
                    }
                }
            });
        });
        ui.add_space(10.0);
    }
    actions
}
/// A preset's header with its whole-preset controls, followed by its ports.
fn preset_section(
    ui: &mut egui::Ui,
    rows: &Rows,
    remote: &Group,
    index: usize,
    preset: &mut PresetConfig,
    actions: &mut Vec<Action>,
) {
    let remote_id = remote.remote_id;
    let active = preset
        .ports
        .iter()
        .filter(|p| {
            rows.snapshots
                .get(&TunnelKey {
                    remote_id,
                    port_id: p.id,
                })
                .is_some_and(|s| s.active)
        })
        .count();
    let running = active > 0;
    let context = format!("{}, {}", preset.name, remote.context);
    let group = Group {
        preset: Some(index),
        context: &context,
        ..*remote
    };
    let accent = theme::palette(ui).accent;
    ui.add_space(6.0);
    // The box reaches into the card's padding (inner margin + stroke), so the rows stay
    // aligned with the remote's own ports.
    let section = egui::Frame::new()
        .fill(accent.gamma_multiply(0.07))
        .stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.35)))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(8, 2))
        .outer_margin(egui::Margin {
            left: -9,
            right: -9,
            top: 0,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(ROW_HEIGHT);
                let toggle = if preset.expanded {
                    "Collapse"
                } else {
                    "Expand"
                };
                let response = chevron(ui, preset.expanded);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::Button,
                        true,
                        format!("{toggle}: {context}"),
                    )
                });
                if response.on_hover_text(toggle).clicked() {
                    preset.expanded = !preset.expanded;
                    actions.push(Action::Dirty);
                }
                let tag = ui.label(
                    RichText::new("Preset")
                        .size(12.0)
                        .color(theme::palette(ui).accent_text),
                );
                let title_width = (ui.available_width() - 330.0).max(60.0);
                cell(ui, title_width, |ui| {
                    let field = egui::TextEdit::singleline(&mut preset.name)
                        .desired_width((title_width * 0.5).min(200.0))
                        .hint_text("Preset name")
                        .frame(egui::Frame::NONE)
                        .font(egui::TextStyle::Body);
                    if ui
                        .add(field)
                        .labelled_by(tag.id)
                        .on_hover_text("Edit preset name")
                        .changed()
                    {
                        actions.push(Action::Dirty);
                    }
                    let (file, path) = match &preset.file {
                        Some(path) => (
                            path.file_name().map_or_else(
                                || path.display().to_string(),
                                |f| f.to_string_lossy().into_owned(),
                            ),
                            path.display().to_string(),
                        ),
                        None => ("Not saved".into(), "Not saved to a file".into()),
                    };
                    ui.add(egui::Label::new(RichText::new(file).size(12.0).weak()).truncate())
                        .on_hover_text(path);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    options_menu(
                        ui,
                        format!("Preset options: {context}"),
                        "Preset options",
                        |ui| {
                            if button(ui, "Save to file", &context, true).clicked() {
                                actions.push(Action::SavePreset(remote_id, index, false));
                                ui.close();
                            }
                            if button(ui, "Save as…", &context, true).clicked() {
                                actions.push(Action::SavePreset(remote_id, index, true));
                                ui.close();
                            }
                            let command =
                                button(ui, "Show SSH command", &context, !preset.ports.is_empty())
                                    .on_disabled_hover_text("The preset has no ports.");
                            if command.clicked() {
                                actions.push(Action::PresetCommand(remote_id, index));
                                ui.close();
                            }
                            ui.separator();
                            let remove = button(ui, "Remove preset", &context, !running)
                                .on_disabled_hover_text("Stop the preset before removing it.");
                            if remove.clicked() {
                                actions.push(Action::RemovePreset(remote_id, index));
                                ui.close();
                            }
                        },
                    );
                    let add = egui::Button::new("+ Add port").frame_when_inactive(false);
                    if labeled(ui, add, "Add port", &context, true).clicked() {
                        actions.push(Action::AddPort(remote_id, Some(index)));
                    }
                    let size = vec2(rows.widths[5], 0.0);
                    let stop = egui::Button::new("Stop all").min_size(size);
                    if labeled(ui, stop, "Stop all", &context, running)
                        .on_disabled_hover_text("No port in this preset is running.")
                        .clicked()
                    {
                        actions.push(Action::StopPreset(remote_id, index));
                    }
                    let blocked = if preset.ports.is_empty() {
                        Some("This preset has no ports.")
                    } else if active == preset.ports.len() {
                        Some("All ports in this preset are running.")
                    } else {
                        rows.blocks
                            .presets
                            .get(&(remote_id, index))
                            .map(String::as_str)
                    };
                    let palette = theme::palette(ui);
                    let start =
                        egui::Button::new(RichText::new("Start all").color(palette.accent_text))
                            .fill(palette.accent.gamma_multiply(0.18))
                            .min_size(size);
                    let mut response = labeled(ui, start, "Start all", &context, blocked.is_none());
                    if let Some(reason) = blocked {
                        response = response.on_disabled_hover_text(reason);
                    }
                    if response.clicked() {
                        actions.push(Action::StartPreset(remote_id, index));
                    }
                });
            });
            if !preset.expanded {
                return vec![];
            }
            if preset.ports.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(30.0);
                    ui.weak("No ports in this preset.");
                });
                ui.add_space(4.0);
                return vec![];
            }
            port_grid(ui, rows, &group, &mut preset.ports, actions).1
        });
    drop_target(ui, section.response.rect, &section.inner, &group, actions);
}
/// Draws the ports and returns the grid's rect with each row's vertical extent.
fn port_grid(
    ui: &mut egui::Ui,
    rows: &Rows,
    group: &Group,
    ports: &mut [PortConfig],
    actions: &mut Vec<Action>,
) -> (egui::Rect, Vec<egui::Rangef>) {
    let grid = egui::Grid::new("ports")
        .num_columns(9)
        .min_col_width(0.0)
        .spacing([GAP, 0.0])
        .striped(true)
        .show(ui, |ui| {
            ports
                .iter_mut()
                .map(|port| port_row(ui, rows, group, port, actions))
                .collect::<Vec<_>>()
        });
    let rect = grid.response.rect;
    if let Some(dragged) = dragged_port(ui.ctx(), group.remote_id)
        && let Some(position) = ports.iter().position(|p| p.id == dragged.port_id)
    {
        let row = egui::Rect::from_x_y_ranges(rect.x_range(), grid.inner[position]);
        let accent = theme::palette(ui).accent;
        ui.painter()
            .rect_filled(row, 4, accent.gamma_multiply(0.12));
    }
    (rect, grid.inner)
}
/// While a port of the group's remote is dragged over `zone`, marks where it would land
/// among the `rows` and moves it there on release.
fn drop_target(
    ui: &egui::Ui,
    zone: egui::Rect,
    rows: &[egui::Rangef],
    group: &Group,
    actions: &mut Vec<Action>,
) {
    let Some(key) = dragged_port(ui.ctx(), group.remote_id) else {
        return;
    };
    let Some(pointer) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    if !ui.rect_contains_pointer(zone) {
        return;
    }
    // Without visible rows, as in a collapsed preset, the port goes at the end.
    let index = rows
        .iter()
        .position(|r| pointer.y < r.center())
        .unwrap_or(if rows.is_empty() {
            usize::MAX
        } else {
            rows.len()
        });
    let stroke = egui::Stroke::new(2.0, theme::palette(ui).accent);
    match rows
        .get(index)
        .map(|r| r.min)
        .or(rows.last().map(|r| r.max))
    {
        Some(y) => {
            ui.painter().hline(zone.x_range().shrink(4.0), y, stroke);
        }
        None => {
            ui.painter()
                .rect_stroke(zone, 8, stroke, egui::StrokeKind::Inside);
        }
    }
    if ui.input(|i| i.pointer.any_released()) {
        egui::DragAndDrop::clear_payload(ui.ctx());
        actions.push(Action::MovePort {
            key,
            preset: group.preset,
            index,
        });
    }
}
/// Six dots that drag a port to another position or into a preset.
fn drag_handle(ui: &mut egui::Ui, key: TunnelKey, context: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(HANDLE, ROW_HEIGHT), egui::Sense::drag());
    response.dnd_set_drag_payload(DraggedPort(key));
    let color = if response.hovered() || response.dragged() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    for dx in [-2.5, 2.5] {
        for dy in [-5.0, 0.0, 5.0] {
            ui.painter()
                .circle_filled(rect.center() + vec2(dx, dy), 1.4, color);
        }
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Unknown,
            ui.is_enabled(),
            format!("Move port: {context}"),
        )
    });
    response.on_hover_text("Drag to reorder or move into a preset")
}
/// One line naming a port, such as "80 → 8080 · web".
pub fn port_summary(port: &PortConfig) -> String {
    let arrow = match port.direction {
        Forward::Local => "→",
        Forward::Remote => "←",
    };
    let label = port
        .label
        .as_deref()
        .map(|l| format!(" · {l}"))
        .unwrap_or_default();
    format!("{} {arrow} {}{label}", port.remote_port, port.local_port)
}
/// Draws one port row and returns its vertical extent.
fn port_row(
    ui: &mut egui::Ui,
    rows: &Rows,
    group: &Group,
    port: &mut PortConfig,
    actions: &mut Vec<Action>,
) -> egui::Rangef {
    let (widths, headers) = (rows.widths, rows.headers);
    let key = TunnelKey {
        remote_id: group.remote_id,
        port_id: port.id,
    };
    let snapshot = rows.snapshots.get(&key).cloned().unwrap_or_default();
    let context = format!("{}, local port {}", group.context, port.local_port);
    let handle = ui
        .push_id((port.id, "handle"), |ui| drag_handle(ui, key, &context))
        .inner;
    if handle.dragged()
        && let Some(pointer) = ui.ctx().pointer_latest_pos()
    {
        // Offset from the pointer so the drop targets underneath stay hovered.
        egui::Area::new(handle.id.with("preview"))
            .order(egui::Order::Tooltip)
            .fixed_pos(pointer + vec2(14.0, 8.0))
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(port_summary(port)));
            });
    }
    let (local, remote, listen) = (port.local_port, port.remote_port, port.listen_address());
    // The arrow points to the side where clients connect.
    let (label, mut hover) = match port.direction {
        Forward::Local => (
            "Remote to local",
            format!(
                "Remote port {remote} is reachable on this computer at {listen}:{local} (ssh -L)."
            ),
        ),
        Forward::Remote => (
            "Local to remote",
            format!("Local port {local} is reachable on the remote at {listen}:{remote} (ssh -R)."),
        ),
    };
    hover.push_str(if snapshot.active {
        "\nStop the tunnel to change the direction."
    } else {
        "\nClick to reverse the direction."
    });
    for (column, value) in [(0, &mut port.remote_port), (2, &mut port.local_port)] {
        cell(ui, widths[column], |ui| {
            ui.push_id((port.id, column), |ui| {
                ui.add_enabled_ui(!snapshot.active, |ui| {
                    let field = egui::DragValue::new(value).range(1..=65535).speed(1.0);
                    if ui
                        .add_sized([widths[column] - 8.0, 24.0], field)
                        .labelled_by(headers[column / 2])
                        .changed()
                    {
                        actions.push(Action::Dirty);
                    }
                });
            })
        });
        if column == 0 {
            cell(ui, widths[1], |ui| {
                ui.push_id((port.id, "direction"), |ui| {
                    let enabled = !snapshot.active;
                    if direction_button(ui, port.direction, label, &hover, &context, enabled)
                        .clicked()
                        && enabled
                    {
                        port.direction = match port.direction {
                            Forward::Local => Forward::Remote,
                            Forward::Remote => Forward::Local,
                        };
                        actions.push(Action::Dirty);
                    }
                })
            });
        }
    }
    cell(ui, widths[3], |ui| {
        ui.push_id((port.id, "label"), |ui| {
            let mut value = port.label.clone().unwrap_or_default();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut value)
                        .desired_width(widths[3])
                        .hint_text("—")
                        .frame(egui::Frame::NONE),
                )
                .labelled_by(headers[2])
                .on_hover_text("Edit service label")
                .changed()
            {
                port.label = (!value.is_empty()).then_some(value);
                actions.push(Action::Dirty);
            }
        })
    });
    cell(ui, widths[4], |ui| {
        let color = status_color(ui, snapshot.status);
        let status = snapshot
            .retry_in
            .map(|seconds| format!("Retry {}/5 · {seconds}s", snapshot.retry_count))
            .unwrap_or_else(|| status_label(snapshot.status).into());
        let response = status_pill(ui, &status, color, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("{context}: {status}. Open details"),
            )
        });
        let detail = snapshot
            .failure
            .as_ref()
            .map(|f| f.message.as_str())
            .unwrap_or(
                if snapshot.status == TunnelStatus::Listening && port.direction == Forward::Remote {
                    "Tunnel is ready. Local service availability isn’t checked."
                } else if snapshot.status == TunnelStatus::Listening {
                    "Tunnel is ready. Remote service availability isn’t checked."
                } else {
                    "View tunnel details."
                },
            );
        if response.on_hover_text(detail).clicked() {
            actions.push(Action::Details(key));
        }
    });
    cell(ui, widths[5], |ui| {
        let size = vec2(widths[5], 0.0);
        if snapshot.active {
            if labeled(
                ui,
                egui::Button::new("Stop").min_size(size),
                "Stop",
                &context,
                true,
            )
            .clicked()
            {
                actions.push(Action::Stop(key));
            }
        } else {
            let label = if snapshot.status == TunnelStatus::Failed {
                "Retry"
            } else {
                "Start"
            };
            let palette = theme::palette(ui);
            let start = egui::Button::new(RichText::new(label).color(palette.accent_text))
                .fill(palette.accent.gamma_multiply(0.18))
                .min_size(size);
            let blocked = rows.blocks.ports.get(&key);
            let mut response = labeled(ui, start, label, &context, blocked.is_none());
            if let Some(reason) = blocked {
                response = response.on_disabled_hover_text(reason);
            }
            if response.clicked() {
                actions.push(Action::Start(key));
            }
        }
    });
    cell(ui, widths[6], |ui| {
        ui.push_id((port.id, "remove"), |ui| {
            if icon_button(
                ui,
                "🗑",
                "Remove port",
                "Remove port",
                &context,
                !snapshot.active,
            )
            .clicked()
            {
                actions.push(Action::RemovePort(key));
            }
        })
    });
    cell(ui, widths[7], |ui| {
        ui.push_id((port.id, "options"), |ui| {
            options_menu(
                ui,
                format!("Port options: {context}"),
                "Port options",
                |ui| {
                    if snapshot.status == TunnelStatus::ReconnectWaiting
                        && button(ui, "Retry now", &context, true).clicked()
                    {
                        actions.push(Action::Start(key));
                        ui.close();
                    }
                    if button(ui, "Details", &context, true).clicked() {
                        actions.push(Action::Details(key));
                        ui.close();
                    }
                    if button(ui, "Show SSH command", &context, true).clicked() {
                        actions.push(Action::PortCommand(key));
                        ui.close();
                    }
                    if theme::checkbox(
                        ui,
                        !snapshot.active,
                        &mut port.auto_reconnect,
                        "Auto reconnect",
                    )
                    .changed()
                    {
                        actions.push(Action::Dirty);
                    }
                    let hover = match port.direction {
                        Forward::Local => {
                            "Listen on all interfaces so other computers on the \
                            network can connect. The firewall must allow the port."
                        }
                        Forward::Remote => {
                            "Listen on all interfaces of the remote. The SSH \
                            server needs GatewayPorts clientspecified, or it keeps loopback."
                        }
                    };
                    if theme::checkbox(
                        ui,
                        !snapshot.active,
                        &mut port.listen_all,
                        "Listen on 0.0.0.0",
                    )
                    .on_hover_text(hover)
                    .on_disabled_hover_text("Stop the tunnel to change the listen address.")
                    .changed()
                    {
                        actions.push(Action::Dirty);
                    }
                    if group.preset.is_some() || !group.presets.is_empty() {
                        ui.separator();
                        ui.menu_button("Move to preset", |ui| {
                            let mut move_to = |ui: &mut egui::Ui, preset, label: &str| {
                                if button(ui, label, &context, true).clicked() {
                                    actions.push(Action::MovePort {
                                        key,
                                        preset,
                                        index: usize::MAX,
                                    });
                                    ui.close();
                                }
                            };
                            for (i, name) in group.presets.iter().enumerate() {
                                if group.preset != Some(i) {
                                    let name = if name.trim().is_empty() {
                                        "Unnamed preset"
                                    } else {
                                        name
                                    };
                                    move_to(ui, Some(i), name);
                                }
                            }
                            if group.preset.is_some() {
                                if group.presets.len() > 1 {
                                    ui.separator();
                                }
                                move_to(ui, None, "Out of preset");
                            }
                        });
                    }
                },
            );
        })
    });
    ui.end_row();
    handle.rect.y_range()
}
pub struct RemoteEditor {
    pub remote_id: Option<RemoteId>,
    pub label: String,
    pub alias_mode: bool,
    pub alias: String,
    /// Alias suggestions are shown after typing and hidden again once one is picked.
    alias_suggest: bool,
    /// The arrow button lists every alias instead of only the ones matching the text.
    alias_show_all: bool,
    alias_highlight: Option<usize>,
    pub host: String,
    pub username: String,
    pub ssh_port: String,
    /// Comma-separated ProxyJump hops.
    pub jump: String,
    pub error: Option<String>,
}
impl Default for RemoteEditor {
    fn default() -> Self {
        Self {
            remote_id: None,
            label: String::new(),
            alias_mode: true,
            alias: String::new(),
            alias_suggest: false,
            alias_show_all: false,
            alias_highlight: None,
            host: String::new(),
            username: String::new(),
            ssh_port: String::new(),
            jump: String::new(),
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
                jump,
            } => {
                editor.alias_mode = false;
                editor.host = host.clone();
                editor.username = username.clone().unwrap_or_default();
                editor.ssh_port = port.map(|p| p.to_string()).unwrap_or_default();
                editor.jump = jump.join(", ");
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
                jump: self
                    .jump
                    .split([',', ';'])
                    .map(str::trim)
                    .filter(|hop| !hop.is_empty())
                    .map(Into::into)
                    .collect(),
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
            .id(egui::Id::unique("remote_editor"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(340.0);
                let segments = egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(8)
                    .inner_margin(3);
                segments.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let width = (ui.available_width() - 2.0) / 2.0;
                        for (mode, text) in [(true, "SSH alias"), (false, "Custom host")] {
                            let selected = self.alias_mode == mode;
                            let segment = if selected {
                                let raised = if ui.visuals().dark_mode {
                                    ui.visuals().widgets.inactive.weak_bg_fill
                                } else {
                                    theme::palette(ui).card
                                };
                                egui::Button::new(RichText::new(text).strong()).fill(raised)
                            } else {
                                egui::Button::new(RichText::new(text).weak())
                                    .frame_when_inactive(false)
                            };
                            let response = ui.add_sized([width, 26.0], segment);
                            response.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::RadioButton,
                                    true,
                                    selected,
                                    text,
                                )
                            });
                            if response.clicked() && !selected {
                                self.alias_mode = mode;
                                self.error = None;
                            }
                        }
                    });
                });
                ui.add_space(12.0);
                egui::Grid::new("remote_fields")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        if self.alias_mode {
                            let label = ui.label("Alias");
                            ui.horizontal(|ui| self.alias_field(ui, label.id, entries));
                            ui.end_row();
                        } else {
                            editor_field(ui, "Host", &mut self.host, "");
                            editor_field(ui, "Username", &mut self.username, "Optional");
                            editor_field(ui, "SSH port", &mut self.ssh_port, "Default");
                            editor_field(
                                ui,
                                "Jump hosts",
                                &mut self.jump,
                                "Optional: user@bastion:22, host2",
                            );
                        }
                        editor_field(ui, "Label", &mut self.label, "Optional");
                    });
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    theme::banner(ui, theme::palette(ui).error, |ui| {
                        ui.label(error);
                    });
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let confirm = theme::primary(ui, if editing { "Save" } else { "Add" });
                        if ui.add(confirm).clicked() {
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
    /// Alias text field with a dropdown of configured aliases: typing lists those that start
    /// with the typed text, the arrow button lists all. Arrow keys move the highlight and
    /// Enter picks it; a click picks too.
    fn alias_field(
        &mut self,
        ui: &mut egui::Ui,
        label: egui::Id,
        entries: &[porter::ssh_config::SshHostEntry],
    ) {
        let id = egui::Id::unique("alias_field");
        // Read focus before the field runs: a click on a suggestion takes focus from the
        // field in this same frame, and the popup must still be there to receive it.
        let focused = ui.memory(|m| m.has_focus(id));
        let typed = self.alias.trim().to_lowercase();
        let matches: Vec<&str> = entries
            .iter()
            .map(|e| e.alias.as_str())
            .filter(|a| {
                self.alias_show_all || !typed.is_empty() && a.to_lowercase().starts_with(&typed)
            })
            .collect();
        let suggesting = focused && self.alias_suggest && !matches.is_empty();
        let mut picked = None;
        let mut moved = false;
        if suggesting {
            let (down, up, enter) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    self.alias_highlight.is_some()
                        && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                )
            });
            let last = matches.len() - 1;
            moved = down || up;
            if down {
                self.alias_highlight = Some(self.alias_highlight.map_or(0, |h| (h + 1).min(last)));
            }
            if up {
                self.alias_highlight = self.alias_highlight.and_then(|h| h.checked_sub(1));
            }
            if enter {
                picked = self.alias_highlight.map(|h| matches[h.min(last)]);
            }
        }
        let mut output = egui::TextEdit::singleline(&mut self.alias)
            .id(id)
            .desired_width(if entries.is_empty() { 250.0 } else { 220.0 })
            .show(ui);
        let response = output.response.response.clone().labelled_by(label);
        if response.changed() {
            self.alias_suggest = true;
            self.alias_show_all = false;
            self.alias_highlight = None;
        }
        let mut anchor = response.rect;
        if !entries.is_empty() {
            ui.spacing_mut().item_spacing.x = 6.0;
            let size = vec2(24.0, response.rect.height());
            let toggle = ui.add(egui::Button::new("").min_size(size));
            let color = ui.style().interact(&toggle).fg_stroke.color;
            let c = toggle.rect.center();
            ui.painter().add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(-4.0, -2.0),
                    c + vec2(4.0, -2.0),
                    c + vec2(0.0, 3.0),
                ],
                color,
                egui::Stroke::NONE,
            ));
            anchor = anchor.union(toggle.rect);
            toggle.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Choose SSH alias")
            });
            if toggle.on_hover_text("Choose SSH alias").clicked() {
                let close = suggesting && self.alias_show_all;
                self.alias_suggest = !close;
                self.alias_show_all = !close;
                self.alias_highlight = None;
                // The field keeps focus so the arrow keys and Enter work in the full list.
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
        if suggesting {
            egui::Popup::from_response(&response)
                .anchor(anchor)
                .open(true)
                .width(anchor.width())
                .show(|ui| {
                    // A solid bar stays visible whenever items are hidden, not only on hover.
                    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for (i, alias) in matches.iter().enumerate() {
                                let item = ui.add(
                                    egui::Button::selectable(
                                        self.alias_highlight == Some(i),
                                        *alias,
                                    )
                                    .min_size(egui::vec2(ui.available_width(), 0.0)),
                                );
                                if moved && self.alias_highlight == Some(i) {
                                    item.scroll_to_me(None);
                                }
                                if item.clicked() {
                                    picked = Some(*alias);
                                }
                            }
                        });
                });
        }
        if let Some(alias) = picked {
            self.alias = alias.to_owned();
            self.alias_suggest = false;
            self.alias_show_all = false;
            self.alias_highlight = None;
            // Keep typing at the end of the picked alias.
            let end = egui::text::CCursor::new(self.alias.chars().count());
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::one(end)));
            output.state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
}
/// Creates a preset in a remote, optionally moving some of its existing ports into it.
pub struct PresetEditor {
    pub remote_id: RemoteId,
    pub name: String,
    /// The remote's plain ports, each with whether to move it into the preset.
    pub ports: Vec<(PortId, String, bool)>,
    pub error: Option<String>,
}
impl PresetEditor {
    pub fn new(remote: &RemoteConfig) -> Self {
        let ports = remote
            .ports
            .iter()
            .map(|p| (p.id, port_summary(p), false))
            .collect();
        Self {
            remote_id: remote.id,
            name: format!("Preset {}", remote.presets.len() + 1),
            ports,
            error: None,
        }
    }
    /// Returns Some(true) for Create, Some(false) for Cancel.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<bool> {
        let mut open = true;
        let mut result = None;
        egui::Window::new("New preset")
            .id(egui::Id::unique("preset_editor"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .auto_sized()
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.set_width(340.0);
                egui::Grid::new("preset_fields")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| editor_field(ui, "Name", &mut self.name, ""));
                if !self.ports.is_empty() {
                    ui.add_space(10.0);
                    ui.label(RichText::new("Move existing ports into the preset").weak());
                    ui.add_space(2.0);
                    for (_, text, checked) in &mut self.ports {
                        theme::checkbox(ui, true, checked, text);
                    }
                }
                if let Some(error) = &self.error {
                    ui.add_space(8.0);
                    theme::banner(ui, theme::palette(ui).error, |ui| {
                        ui.label(error);
                    });
                }
                ui.add_space(14.0);
                // The row keeps the right-to-left layout from taking the window's full height.
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::primary(ui, "Create")).clicked() {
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
                next_port_id: 3,
                ports: vec![PortConfig::new(PortId::new(1).unwrap())],
                presets: vec![PresetConfig {
                    name: "Dev".into(),
                    file: None,
                    expanded: true,
                    ports: vec![PortConfig::new(PortId::new(2).unwrap())],
                }],
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            remote_rows(ui, &mut config, &HashMap::new(), &Blocks::default());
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
        for label in [
            "Start all: Dev, Example",
            "Start: Dev, Example, local port 8080",
        ] {
            assert!(labels.contains(&label), "{label}");
        }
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
        editor.jump = " a@b:2200 , c; d ".into();
        assert!(editor.target().is_ok());
        let remote = RemoteConfig {
            id: RemoteId::new(1).unwrap(),
            label: None,
            target: editor.target().unwrap(),
            expanded: true,
            next_port_id: 1,
            ports: vec![],
            presets: vec![],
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
