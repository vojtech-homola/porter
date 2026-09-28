use super::TrayCommand;
use eframe::egui;
use ksni::blocking::TrayMethods;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
    mpsc,
};

struct Tray {
    ctx: egui::Context,
    commands: Arc<Mutex<Vec<TrayCommand>>>,
    status: Arc<AtomicU8>,
    icon: ksni::Icon,
}
impl Tray {
    fn send(&self, command: TrayCommand) {
        let mut commands = self.commands.lock().unwrap();
        if commands.len() < 32 {
            commands.push(command);
        }
        self.ctx.request_repaint();
    }
}
impl ksni::Tray for Tray {
    fn id(&self) -> String {
        format!("porter-{}", std::process::id())
    }
    fn title(&self) -> String {
        "Porter".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.send(TrayCommand::Show);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        vec![
            ksni::menu::StandardItem {
                label: "Show Porter".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::Show)),
                ..Default::default()
            }
            .into(),
            ksni::menu::StandardItem {
                label: "Exit Porter".into(),
                activate: Box::new(|tray: &mut Self| tray.send(TrayCommand::Exit)),
                ..Default::default()
            }
            .into(),
        ]
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.status.store(2, Ordering::Release);
        self.send(TrayCommand::Unavailable);
        true
    }
    fn watcher_online(&self) {
        self.status.store(1, Ordering::Release);
        self.send(TrayCommand::Available);
    }
}
pub struct TrayController {
    commands: Arc<Mutex<Vec<TrayCommand>>>,
    status: Arc<AtomicU8>,
    _lifetime: mpsc::Sender<()>,
}
impl TrayController {
    pub fn new(ctx: egui::Context) -> Result<Self, String> {
        let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/porter-32.png"))
            .map_err(|e| e.to_string())?;
        let argb = icon
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[3], p[0], p[1], p[2]])
            .collect();
        let commands = Arc::new(Mutex::new(vec![]));
        let status = Arc::new(AtomicU8::new(0));
        let tray = Tray {
            ctx: ctx.clone(),
            commands: commands.clone(),
            status: status.clone(),
            icon: ksni::Icon {
                width: icon.width as i32,
                height: icon.height as i32,
                data: argb,
            },
        };
        let (lifetime, finished) = mpsc::channel();
        let s = status.clone();
        let q = commands.clone();
        std::thread::spawn(move || match tray.spawn() {
            Ok(handle) => {
                if s.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    q.lock().unwrap().push(TrayCommand::Available);
                }
                ctx.request_repaint();
                let _ = finished.recv();
                handle.shutdown();
            }
            Err(_) => {
                s.store(2, Ordering::Release);
                q.lock().unwrap().push(TrayCommand::Unavailable);
                ctx.request_repaint();
            }
        });
        Ok(Self {
            commands,
            status,
            _lifetime: lifetime,
        })
    }
    pub fn available(&self) -> bool {
        self.status.load(Ordering::Acquire) == 1
    }
    pub fn poll(&self) -> Vec<TrayCommand> {
        std::mem::take(&mut *self.commands.lock().unwrap())
    }
}
