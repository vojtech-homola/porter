use std::sync::Arc;

use eframe::egui;
use tray_icon::Icon;

pub fn egui_icon() -> Arc<egui::IconData> {
    let (rgba, width, height) = porter_icon_rgba(64);
    Arc::new(egui::IconData {
        rgba,
        width,
        height,
    })
}

pub fn tray_icon() -> Result<Icon, String> {
    let (rgba, width, height) = porter_icon_rgba(32);
    Icon::from_rgba(rgba, width, height)
        .map_err(|error| format!("could not create Porter tray icon: {error}"))
}

fn porter_icon_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    let mut canvas = Canvas::new(size, size);
    canvas.clear([0, 0, 0, 0]);

    let scale = size as f32 / 64.0;
    canvas.rounded_rect(
        2.0 * scale,
        2.0 * scale,
        60.0 * scale,
        60.0 * scale,
        14.0 * scale,
        [122, 23, 58, 255],
    );
    canvas.rounded_rect(
        4.0 * scale,
        4.0 * scale,
        56.0 * scale,
        56.0 * scale,
        12.0 * scale,
        [244, 228, 198, 255],
    );

    canvas.rect(
        28.0 * scale,
        6.0 * scale,
        8.0 * scale,
        11.0 * scale,
        [202, 150, 78, 255],
    );
    canvas.rect(
        27.0 * scale,
        13.0 * scale,
        10.0 * scale,
        5.0 * scale,
        [90, 16, 43, 255],
    );

    canvas.polygon(
        &[
            (25.0 * scale, 14.0 * scale),
            (39.0 * scale, 14.0 * scale),
            (36.0 * scale, 21.0 * scale),
            (36.0 * scale, 27.0 * scale),
            (45.0 * scale, 36.0 * scale),
            (45.0 * scale, 53.0 * scale),
            (41.0 * scale, 60.0 * scale),
            (23.0 * scale, 60.0 * scale),
            (19.0 * scale, 54.0 * scale),
            (19.0 * scale, 36.0 * scale),
            (28.0 * scale, 27.0 * scale),
            (28.0 * scale, 21.0 * scale),
        ],
        [90, 16, 43, 255],
    );

    canvas.polygon(
        &[
            (28.0 * scale, 16.0 * scale),
            (36.0 * scale, 16.0 * scale),
            (34.0 * scale, 21.0 * scale),
            (34.0 * scale, 29.0 * scale),
            (42.0 * scale, 37.0 * scale),
            (42.0 * scale, 52.0 * scale),
            (39.0 * scale, 57.0 * scale),
            (25.0 * scale, 57.0 * scale),
            (22.0 * scale, 53.0 * scale),
            (22.0 * scale, 37.0 * scale),
            (30.0 * scale, 29.0 * scale),
            (30.0 * scale, 21.0 * scale),
        ],
        [155, 35, 80, 255],
    );

    canvas.polygon(
        &[
            (27.0 * scale, 28.0 * scale),
            (32.0 * scale, 27.0 * scale),
            (29.0 * scale, 37.0 * scale),
            (28.0 * scale, 52.0 * scale),
            (30.0 * scale, 56.0 * scale),
            (27.0 * scale, 56.0 * scale),
            (25.0 * scale, 51.0 * scale),
            (25.0 * scale, 37.0 * scale),
        ],
        [209, 74, 114, 140],
    );

    canvas.rounded_rect(
        22.0 * scale,
        34.0 * scale,
        20.0 * scale,
        16.0 * scale,
        2.0 * scale,
        [255, 246, 223, 255],
    );
    canvas.rect(
        26.0 * scale,
        38.0 * scale,
        12.0 * scale,
        3.0 * scale,
        [122, 23, 58, 255],
    );
    canvas.rect(
        26.0 * scale,
        44.0 * scale,
        12.0 * scale,
        2.0 * scale,
        [122, 23, 58, 255],
    );
    canvas.rounded_rect(
        27.0 * scale,
        52.0 * scale,
        10.0 * scale,
        4.0 * scale,
        1.5 * scale,
        [90, 16, 43, 255],
    );

    (canvas.rgba, size, size)
}

struct Canvas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; (width * height * 4) as usize],
        }
    }

    fn clear(&mut self, color: [u8; 4]) {
        for pixel in self.rgba.chunks_exact_mut(4) {
            pixel.copy_from_slice(&color);
        }
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: [u8; 4]) {
        self.shape(color, |px, py| {
            px >= x && px <= x + width && py >= y && py <= y + height
        });
    }

    fn rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: [u8; 4],
    ) {
        self.shape(color, |px, py| {
            if px < x || px > x + width || py < y || py > y + height {
                return false;
            }

            let cx = px.clamp(x + radius, x + width - radius);
            let cy = py.clamp(y + radius, y + height - radius);
            let dx = px - cx;
            let dy = py - cy;
            dx * dx + dy * dy <= radius * radius
        });
    }

    fn polygon(&mut self, points: &[(f32, f32)], color: [u8; 4]) {
        self.shape(color, |px, py| point_in_polygon(px, py, points));
    }

    fn shape(&mut self, color: [u8; 4], contains: impl Fn(f32, f32) -> bool) {
        for y in 0..self.height {
            for x in 0..self.width {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                if contains(px, py) {
                    self.blend_pixel(x, y, color);
                }
            }
        }
    }

    fn blend_pixel(&mut self, x: u32, y: u32, src: [u8; 4]) {
        let index = ((y * self.width + x) * 4) as usize;
        let src_alpha = src[3] as f32 / 255.0;
        let dst_alpha = self.rgba[index + 3] as f32 / 255.0;
        let out_alpha = src_alpha + dst_alpha * (1.0 - src_alpha);

        if out_alpha <= f32::EPSILON {
            return;
        }

        for (channel, value) in src.iter().take(3).enumerate() {
            let src_channel = *value as f32 / 255.0;
            let dst_channel = self.rgba[index + channel] as f32 / 255.0;
            let out =
                (src_channel * src_alpha + dst_channel * dst_alpha * (1.0 - src_alpha)) / out_alpha;
            self.rgba[index + channel] = (out * 255.0).round() as u8;
        }
        self.rgba[index + 3] = (out_alpha * 255.0).round() as u8;
    }
}

fn point_in_polygon(x: f32, y: f32, points: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut previous = points.len() - 1;

    for current in 0..points.len() {
        let (xi, yi) = points[current];
        let (xj, yj) = points[previous];
        let intersects = (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi;
        if intersects {
            inside = !inside;
        }
        previous = current;
    }

    inside
}
