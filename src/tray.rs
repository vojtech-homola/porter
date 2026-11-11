use eframe::egui;
use std::sync::{Arc, Mutex};
use tray_icon::{
    MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
#[derive(Clone, Copy)]
pub enum TrayCommand {
    Show,
    Exit,
}
pub struct TrayController {
    _icon: TrayIcon,
    pending: Arc<Mutex<Vec<TrayCommand>>>,
}
impl TrayController {
    pub fn new(ctx: egui::Context) -> Result<Self, String> {
        let menu = Menu::new();
        let show = MenuItem::new("Show Porter", true, None);
        let exit = MenuItem::new("Exit Porter", true, None);
        menu.append_items(&[&show, &exit])
            .map_err(|e| e.to_string())?;
        let builder = TrayIconBuilder::new().with_tooltip("Porter");
        let tray_icon = crate::icon::tray_icon()?;
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(tray_icon);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(tray_icon);
        let icon = builder
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(cfg!(target_os = "macos"))
            .build()
            .map_err(|e| e.to_string())?;
        let pending = Arc::new(Mutex::new(Vec::new()));
        let queue = pending.clone();
        let menu_ctx = ctx.clone();
        let show_id = show.id().clone();
        let exit_id = exit.id().clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let command = if event.id() == &show_id {
                Some(TrayCommand::Show)
            } else if event.id() == &exit_id {
                Some(TrayCommand::Exit)
            } else {
                None
            };
            if let Some(command) = command {
                if let Ok(mut q) = queue.lock()
                    && q.len() < 32
                {
                    q.push(command);
                }
                menu_ctx.request_repaint();
            }
        }));
        let queue = pending.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            ) {
                if let Ok(mut q) = queue.lock()
                    && q.len() < 32
                {
                    q.push(TrayCommand::Show);
                }
                ctx.request_repaint();
            }
        }));
        Ok(Self {
            _icon: icon,
            pending,
        })
    }
    pub fn poll(&self) -> Vec<TrayCommand> {
        self.pending
            .lock()
            .map(|mut p| std::mem::take(&mut *p))
            .unwrap_or_default()
    }
}
impl Drop for TrayController {
    fn drop(&mut self) {
        MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}
