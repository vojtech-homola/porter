use eframe::egui;

fn main() -> eframe::Result {
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Porter")
            .with_inner_size([960.0, 640.0])
            .with_min_inner_size([640.0, 420.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Porter",
        native_options,
        Box::new(|_cc| Ok(Box::new(PorterApp::default()))),
    )
}

#[derive(Default)]
struct PorterApp;

impl eframe::App for PorterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Porter");
            ui.label("Rust + egui project skeleton is ready.");
        });
    }
}
