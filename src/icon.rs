use eframe::egui;
use std::sync::Arc;
pub fn egui_icon() -> Arc<egui::IconData> {
    Arc::new(
        eframe::icon_data::from_png_bytes(include_bytes!("../assets/porter-64.png"))
            .expect("checked Porter icon must be a valid PNG"),
    )
}
#[cfg(windows)]
pub fn tray_icon() -> Result<tray_icon::Icon, String> {
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/porter-32.png"))
        .map_err(|e| e.to_string())?;
    tray_icon::Icon::from_rgba(icon.rgba, icon.width, icon.height).map_err(|e| e.to_string())
}
