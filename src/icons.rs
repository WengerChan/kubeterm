//! Small vector icons painted with egui's painter.
//!
//! No icon font, no image files: every glyph is a handful of polylines and circles
//! on a [-1, 1] design grid, so it stays crisp at every DPI and inherits the theme
//! colour. `paint` fits the glyph inside the given square.

use egui::{Color32, Pos2, Rect, Shape, Stroke};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Terminal,
    Cluster,
    Logs,
    Plus,
    Upload,
    Settings,
    Close,
    Minimize,
    Maximize,
    Restore,
    Search,
    SplitRight,
    SplitDown,
    Sidebar,
    ChevronRight,
    Check,
    Keyboard,
    Alert,
    Info,
    Refresh,
    Sort,
    More,
    ChevronDown,
    Filter,
}

/// Paint `icon` centred in `rect`, using at most a square of its short side.
pub fn paint(painter: &egui::Painter, rect: Rect, color: Color32, icon: Icon) {
    let center = rect.center();
    let h = rect.width().min(rect.height()) * 0.5;
    if h <= 0.0 {
        return;
    }
    let p = |x: f32, y: f32| Pos2::new(center.x + x * h, center.y + y * h);
    let stroke = Stroke::new((h * 0.16).clamp(1.2, 2.2), color);
    let thin = Stroke::new((h * 0.12).clamp(1.0, 1.6), color);

    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect::<Vec<_>>(),
            stroke,
        ));
    };
    let poly = |points: &[(f32, f32)]| {
        painter.add(Shape::closed_line(
            points.iter().map(|&(x, y)| p(x, y)).collect::<Vec<_>>(),
            stroke,
        ));
    };
    let dot = |x: f32, y: f32, radius: f32| {
        painter.circle_filled(p(x, y), radius * h, color);
    };

    match icon {
        Icon::Terminal => {
            line(&[(-0.62, -0.42), (-0.2, 0.0), (-0.62, 0.42)]);
            line(&[(0.08, 0.44), (0.62, 0.44)]);
        }
        Icon::Cluster => {
            // three nodes joined in a little mesh
            let top = (0.0, -0.55);
            let left = (-0.52, 0.4);
            let right = (0.52, 0.4);
            painter.line_segment([p(top.0, top.1), p(left.0, left.1)], thin);
            painter.line_segment([p(top.0, top.1), p(right.0, right.1)], thin);
            painter.line_segment([p(left.0, left.1), p(right.0, right.1)], thin);
            for (x, y) in [top, left, right] {
                dot(x, y, 0.24);
            }
        }
        Icon::Logs => {
            for y in [-0.48, 0.0, 0.48] {
                dot(-0.6, y, 0.115);
                line(&[(-0.26, y), (0.6, y)]);
            }
        }
        Icon::Plus => {
            line(&[(-0.5, 0.0), (0.5, 0.0)]);
            line(&[(0.0, -0.5), (0.0, 0.5)]);
        }
        Icon::Upload => {
            line(&[(0.0, 0.36), (0.0, -0.5)]);
            line(&[(-0.36, -0.14), (0.0, -0.5), (0.36, -0.14)]);
            line(&[(-0.62, 0.18), (-0.62, 0.55), (0.62, 0.55), (0.62, 0.18)]);
        }
        Icon::Settings => {
            painter.circle_stroke(p(0.0, 0.0), 0.4 * h, stroke);
            dot(0.0, 0.0, 0.15);
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let (s, c) = a.sin_cos();
                painter.line_segment([p(c * 0.62, s * 0.62), p(c * 0.86, s * 0.86)], stroke);
            }
        }
        Icon::Close => {
            line(&[(-0.45, -0.45), (0.45, 0.45)]);
            line(&[(-0.45, 0.45), (0.45, -0.45)]);
        }
        Icon::ChevronRight => {
            line(&[(-0.18, -0.42), (0.24, 0.0), (-0.18, 0.42)]);
        }
        Icon::Check => {
            line(&[(-0.5, 0.04), (-0.14, 0.4), (0.5, -0.36)]);
        }
        Icon::Keyboard => {
            poly(&[(-0.66, -0.46), (0.66, -0.46), (0.66, 0.46), (-0.66, 0.46)]);
            for x in [-0.36, -0.12, 0.12, 0.36] {
                dot(x, -0.16, 0.075);
            }
            line(&[(-0.3, 0.2), (0.3, 0.2)]);
        }
        Icon::Alert => {
            painter.circle_stroke(p(0.0, 0.0), 0.66 * h, stroke);
            line(&[(0.0, -0.33), (0.0, 0.1)]);
            dot(0.0, 0.36, 0.085);
        }
        Icon::Info => {
            painter.circle_stroke(p(0.0, 0.0), 0.66 * h, stroke);
            dot(0.0, -0.32, 0.085);
            line(&[(0.0, -0.06), (0.0, 0.36)]);
        }
        Icon::Minimize => {
            line(&[(-0.46, 0.0), (0.46, 0.0)]);
        }
        Icon::Maximize => {
            poly(&[(-0.42, -0.42), (0.42, -0.42), (0.42, 0.42), (-0.42, 0.42)]);
        }
        Icon::Restore => {
            poly(&[(-0.06, -0.44), (0.44, -0.44), (0.44, 0.06)]);
            poly(&[(-0.44, -0.06), (0.06, -0.06), (0.06, 0.44), (-0.44, 0.44)]);
        }
        Icon::Search => {
            painter.circle_stroke(p(-0.1, -0.1), 0.44 * h, stroke);
            line(&[(0.22, 0.22), (0.6, 0.6)]);
        }
        Icon::SplitRight => {
            poly(&[(-0.62, -0.52), (0.62, -0.52), (0.62, 0.52), (-0.62, 0.52)]);
            line(&[(0.06, -0.52), (0.06, 0.52)]);
        }
        Icon::SplitDown => {
            poly(&[(-0.62, -0.52), (0.62, -0.52), (0.62, 0.52), (-0.62, 0.52)]);
            line(&[(-0.62, 0.04), (0.62, 0.04)]);
        }
        Icon::Sidebar => {
            poly(&[(-0.66, -0.52), (0.66, -0.52), (0.66, 0.52), (-0.66, 0.52)]);
            line(&[(-0.18, -0.52), (-0.18, 0.52)]);
        }
        Icon::Refresh => {
            // an open ring with an arrow head on the upper right
            let points: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = -2.7 + i as f32 / 24.0 * 4.9;
                    p(a.cos() * 0.5, a.sin() * 0.5)
                })
                .collect();
            painter.add(Shape::line(points, stroke));
            line(&[(0.2, -0.56), (0.56, -0.34), (0.28, -0.12)]);
        }
        Icon::Sort => {
            line(&[(-0.3, 0.4), (-0.3, -0.36)]);
            line(&[(-0.52, -0.14), (-0.3, -0.38), (-0.08, -0.14)]);
            line(&[(0.3, -0.4), (0.3, 0.36)]);
            line(&[(0.08, 0.14), (0.3, 0.38), (0.52, 0.14)]);
        }
        Icon::More => {
            dot(-0.42, 0.0, 0.085);
            dot(0.0, 0.0, 0.085);
            dot(0.42, 0.0, 0.085);
        }
        Icon::ChevronDown => {
            line(&[(-0.42, -0.18), (0.0, 0.24), (0.42, -0.18)]);
        }
        Icon::Filter => {
            // three sliders (the funnel/options glyph from the design)
            for (y, knob) in [(-0.36, -0.2), (0.0, 0.25), (0.36, -0.05)] {
                line(&[(-0.5, y), (0.5, y)]);
                painter.circle_filled(p(knob, y), 0.13 * h, color);
            }
        }
    }
}

/// The app mark: a rounded accent tile with a prompt sign. Used in the tab strip
/// header and as the source for the window icon.
pub fn paint_logo(painter: &egui::Painter, rect: Rect, accent: Color32, on_accent: Color32) {
    let radius = egui::CornerRadius::same((rect.width() * 0.24).round().clamp(4.0, 10.0) as u8);
    painter.rect_filled(rect, radius, accent);
    // a soft top highlight so the tile reads as a physical chip
    let highlight = Rect::from_min_size(rect.min, egui::vec2(rect.width(), rect.height() * 0.5));
    painter.rect_filled(
        highlight,
        egui::CornerRadius {
            nw: radius.nw,
            ne: radius.ne,
            sw: 0,
            se: 0,
        },
        Color32::from_white_alpha(18),
    );
    paint(
        painter,
        Rect::from_center_size(rect.center(), rect.size() * 0.7),
        on_accent,
        Icon::Terminal,
    );
}
/// The application icon as RGBA pixels (for the taskbar / Alt+Tab), drawn from the
/// same accent tile + prompt mark as the tab strip logo. No image asset needed.
pub fn app_icon_rgba(theme: &crate::theme::Theme, size: usize) -> Vec<u8> {
    let size = size.max(8);
    let s = size as f32;
    let accent = [
        theme.accent.r() as f32,
        theme.accent.g() as f32,
        theme.accent.b() as f32,
    ];
    let hover = [
        theme.accent_hover.r() as f32,
        theme.accent_hover.g() as f32,
        theme.accent_hover.b() as f32,
    ];
    let ink = [
        theme.on_accent.r() as f32,
        theme.on_accent.g() as f32,
        theme.on_accent.b() as f32,
    ];
    let ss = 4usize;

    let seg_dist = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
        let dx = bx - ax;
        let dy = by - ay;
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((px - (ax + t * dx)).powi(2) + (py - (ay + t * dy)).powi(2)).sqrt()
    };

    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let mut rgb = [0f32; 3];
            let mut alpha = 0f32;
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = (x as f32 + (sx as f32 + 0.5) / ss as f32) / s;
                    let py = (y as f32 + (sy as f32 + 0.5) / ss as f32) / s;
                    // rounded square, radius 26% of the side, centred in the tile
                    let hw = 0.5f32;
                    let r = 0.26f32;
                    let qx = (px - 0.5).abs() - (hw - r);
                    let qy = (py - 0.5).abs() - (hw - r);
                    let sd = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt()
                        + qx.max(qy).min(0.0)
                        - r;
                    if sd > 0.0 {
                        continue;
                    }
                    let t = ((px + py) * 0.5).clamp(0.0, 1.0);
                    let mut c = [
                        accent[0] + (hover[0] - accent[0]) * t,
                        accent[1] + (hover[1] - accent[1]) * t,
                        accent[2] + (hover[2] - accent[2]) * t,
                    ];
                    // the prompt mark: ">" chevron + "_" underscore
                    let w = 0.057f32;
                    let prompt = seg_dist(px, py, 0.30, 0.26, 0.53, 0.50) < w
                        || seg_dist(px, py, 0.53, 0.50, 0.30, 0.74) < w
                        || seg_dist(px, py, 0.55, 0.74, 0.75, 0.74) < w;
                    if prompt {
                        // soften by how deep in the stroke we are
                        c = ink;
                    }
                    rgb[0] += c[0];
                    rgb[1] += c[1];
                    rgb[2] += c[2];
                    alpha += 1.0;
                }
            }
            let n = (ss * ss) as f32;
            let i = (y * size + x) * 4;
            if alpha > 0.0 {
                out[i] = (rgb[0] / alpha).round() as u8;
                out[i + 1] = (rgb[1] / alpha).round() as u8;
                out[i + 2] = (rgb[2] / alpha).round() as u8;
                out[i + 3] = ((alpha / n) * 255.0).round() as u8;
            }
        }
    }
    out
}
