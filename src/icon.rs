use eframe::egui;
use std::sync::Arc;
pub fn egui_icon() -> Arc<egui::IconData> {
    // macOS shows this image in the Dock, so it gets a larger icon drawn on Apple's grid.
    #[cfg(target_os = "macos")]
    let png = include_bytes!("../assets/porter-macos.png");
    #[cfg(not(target_os = "macos"))]
    let png = include_bytes!("../assets/porter-64.png");
    Arc::new(
        eframe::icon_data::from_png_bytes(png).expect("checked Porter icon must be a valid PNG"),
    )
}
pub fn tray_icon() -> Result<tray_icon::Icon, String> {
    // The macOS menu bar uses a monochrome template glyph that the system tints.
    #[cfg(target_os = "macos")]
    let png = include_bytes!("../assets/porter-menubar.png");
    #[cfg(not(target_os = "macos"))]
    let png = include_bytes!("../assets/porter-32.png");
    let icon = eframe::icon_data::from_png_bytes(png).map_err(|e| e.to_string())?;
    tray_icon::Icon::from_rgba(icon.rgba, icon.width, icon.height).map_err(|e| e.to_string())
}
