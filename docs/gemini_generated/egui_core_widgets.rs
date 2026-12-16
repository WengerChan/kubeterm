use egui::{Align, CornerRadius, Frame, Layout, Margin, Response, RichText, Sense, Stroke, Ui, Vec2};
use super::theme::Theme;

#[derive(Clone, Copy)]
pub enum EnvBadge {
    Prod,
    Staging,
    Testing,
}

impl EnvBadge {
    pub fn draw(self, ui: &mut Ui) {
        let (label, fg, bg, bd) = match self {
            Self::Prod => ("Prod", Theme::GREEN_FG, Theme::GREEN_BG, Theme::GREEN_BD),
            Self::Staging => ("Staging", Theme::AMBER_FG, Theme::AMBER_BG, Theme::AMBER_BD),
            Self::Testing => ("Testing", Theme::BLUE_FG, Theme::BLUE_BG, Theme::BLUE_BD),
        };

        Frame::new()
            .fill(bg)
            .stroke(Stroke::new(1.0, bd))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(7, 2))
            .show(ui, |ui| {
                ui.label(RichText::new(label).size(11.0).color(fg));
            });
    }

    pub fn dot_color(self) -> egui::Color32 {
        match self {
            Self::Prod => Theme::GREEN_DOT,
            Self::Staging => Theme::AMBER_FG,
            Self::Testing => Theme::ACCENT_PRIMARY,
        }
    }
}

pub struct ConnectionCard<'a> {
    pub name: &'a str,
    pub subtitle: &'a str,
    pub meta: &'a str,
    pub env: EnvBadge,
    pub selected: bool,
    pub expanded: bool,
}

impl<'a> ConnectionCard<'a> {
    pub fn show(self, ui: &mut Ui) -> Response {
        let frame = if self.selected {
            Frame::new()
                .fill(Theme::BG_SELECTED)
                .stroke(Stroke::new(1.0, Theme::BORDER_STRONG))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
        } else {
            Frame::new()
                .fill(egui::Color32::TRANSPARENT)
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::same(10))
        };

        let inner = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Row 1: Chevron + Name + Right Badge
            ui.horizontal(|ui| {
                let chevron = if self.expanded { "v" } else { ">" };
                ui.label(RichText::new(chevron).size(11.0).color(Theme::TEXT_MUTED));
                ui.label(RichText::new(self.name).size(13.0).strong().color(Theme::TEXT_PRIMARY));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.env.draw(ui);
                });
            });

            ui.add_space(3.0);

            // Row 2: Status dot + context
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.2, self.env.dot_color());
                ui.label(RichText::new(self.subtitle).size(11.5).color(Theme::TEXT_SECONDARY));
            });

            // Row 3: Telemetry
            ui.horizontal(|ui| {
                ui.add_space(26.0);
                ui.label(RichText::new(self.meta).size(11.0).color(Theme::TEXT_MUTED));
            });
        });

        ui.interact(inner.response.rect, ui.id().with(self.name), Sense::click())
    }
}

/// 带顶部蓝色指示条的 Tab（返回 (是否点击切换, 是否点击关闭)）
pub fn workspace_tab(ui: &mut Ui, title: &str, active: bool) -> (bool, bool) {
    let mut clicked = false;
    let mut closed = false;

    let bg = if active { Theme::BG_SELECTED } else { egui::Color32::TRANSPARENT };
    let text_color = if active { Theme::TEXT_PRIMARY } else { Theme::TEXT_SECONDARY };

    let resp = Frame::new()
        .fill(bg)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new(title).size(12.5).color(text_color));
                if ui
                    .add(egui::Button::new(RichText::new("×").size(13.0).color(Theme::TEXT_MUTED)).frame(false))
                    .clicked()
                {
                    closed = true;
                }
            });
        })
        .response;

    let hit = ui.interact(resp.rect, ui.id().with(("tab", title)), Sense::click());
    if hit.clicked() && !closed {
        clicked = true;
    }

    // 激活态顶部 2px 蓝色高亮条
    if active {
        let bar = egui::Rect::from_min_max(
            resp.rect.left_top(),
            egui::pos2(resp.rect.right(), resp.rect.top() + 2.0),
        );
        ui.painter().rect_filled(bar, CornerRadius::ZERO, Theme::ACCENT_PRIMARY);
    }

    (clicked, closed)
}