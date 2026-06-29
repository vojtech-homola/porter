use std::sync::{Arc, Mutex};
use std::thread;

use eframe::egui;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::icon;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    Show,
    Exit,
}

#[derive(Clone)]
pub struct TrayEventPump {
    pending_menu_events: Arc<Mutex<Vec<MenuEvent>>>,
    pending_icon_shows: Arc<Mutex<usize>>,
}

impl TrayEventPump {
    pub fn new(ctx: egui::Context) -> Self {
        let pending_menu_events = Arc::new(Mutex::new(Vec::new()));
        let pending_icon_shows = Arc::new(Mutex::new(0));

        let worker_menu_events = Arc::clone(&pending_menu_events);
        let menu_ctx = ctx.clone();
        thread::spawn(move || {
            while let Ok(event) = MenuEvent::receiver().recv() {
                if let Ok(mut pending) = worker_menu_events.lock() {
                    pending.push(event);
                }
                menu_ctx.request_repaint();
            }
        });

        let worker_icon_shows = Arc::clone(&pending_icon_shows);
        thread::spawn(move || {
            while let Ok(event) = TrayIconEvent::receiver().recv() {
                if matches!(
                    event,
                    TrayIconEvent::DoubleClick {
                        button: MouseButton::Left,
                        ..
                    }
                ) {
                    if let Ok(mut pending) = worker_icon_shows.lock() {
                        *pending += 1;
                    }
                    ctx.request_repaint();
                }
            }
        });

        Self {
            pending_menu_events,
            pending_icon_shows,
        }
    }

    fn drain_menu_events(&self) -> Vec<MenuEvent> {
        self.pending_menu_events
            .lock()
            .map(|mut pending| pending.drain(..).collect())
            .unwrap_or_default()
    }

    fn drain_icon_shows(&self) -> usize {
        self.pending_icon_shows
            .lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default()
    }
}

pub struct TrayController {
    _icon: TrayIcon,
    show_item: MenuItem,
    exit_item: MenuItem,
    events: TrayEventPump,
}

impl TrayController {
    pub fn new(events: TrayEventPump) -> Result<Self, String> {
        let menu = Menu::new();
        let show_item = MenuItem::new("Show Porter", true, None);
        let exit_item = MenuItem::new("Exit", true, None);
        menu.append_items(&[&show_item, &exit_item])
            .map_err(|error| format!("could not build tray menu: {error}"))?;

        let icon = TrayIconBuilder::new()
            .with_tooltip("Porter")
            .with_icon(icon::tray_icon()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|error| format!("could not create tray icon: {error}"))?;

        Ok(Self {
            _icon: icon,
            show_item,
            exit_item,
            events,
        })
    }

    pub fn poll(&self) -> Vec<TrayCommand> {
        let mut commands: Vec<_> = self
            .events
            .drain_menu_events()
            .into_iter()
            .filter_map(|event| {
                if event.id() == self.show_item.id() {
                    Some(TrayCommand::Show)
                } else if event.id() == self.exit_item.id() {
                    Some(TrayCommand::Exit)
                } else {
                    None
                }
            })
            .collect();

        commands.extend((0..self.events.drain_icon_shows()).map(|_| TrayCommand::Show));
        commands
    }
}
