//! Look of the app: graphite surfaces, one coral accent, generous rounding. Everything that
//! is not a stock egui widget (buttons, switch, segmented control, icons) is painted here so
//! the look stays consistent and needs no font glyphs.

use egui::{
    Align2, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Response, Sense,
    Shadow, Stroke, StrokeKind, TextStyle, Ui, pos2, vec2,
};

// ---- palette -------------------------------------------------------------------------------

pub const BG_DEEP: Color32 = Color32::from_rgb(0x0e, 0x0f, 0x12); // viewport
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x13, 0x15, 0x19);
pub const BG_PANEL: Color32 = Color32::from_rgb(0x18, 0x1a, 0x1f); // bars
pub const BG_RAISED: Color32 = Color32::from_rgb(0x1e, 0x21, 0x28); // dialogs
pub const BG_CONTROL: Color32 = Color32::from_rgb(0x24, 0x28, 0x30);
pub const BG_HOVER: Color32 = Color32::from_rgb(0x2d, 0x32, 0x3c);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(0x37, 0x3d, 0x49);
pub const BORDER: Color32 = Color32::from_rgb(0x26, 0x2a, 0x32);
pub const BORDER_LIGHT: Color32 = Color32::from_rgb(0x38, 0x3e, 0x49);

pub const TEXT: Color32 = Color32::from_rgb(0xd5, 0xd9, 0xe0);
pub const TEXT_BRIGHT: Color32 = Color32::from_rgb(0xf5, 0xf6, 0xf8);
pub const TEXT_DIM: Color32 = Color32::from_rgb(0x8b, 0x91, 0x9d);
pub const TEXT_FAINT: Color32 = Color32::from_rgb(0x5d, 0x63, 0x70);

pub const ACCENT: Color32 = Color32::from_rgb(0xff, 0x7a, 0x59);
pub const ACCENT_HOT: Color32 = Color32::from_rgb(0xff, 0x8d, 0x6e);
pub const ACCENT_DOWN: Color32 = Color32::from_rgb(0xd9, 0x5f, 0x41);
pub const SELECT_FILL: Color32 = Color32::from_rgb(0xc9, 0x4f, 0x34);
pub const ON_ACCENT: Color32 = Color32::from_rgb(0x1f, 0x0f, 0x0a);
pub const DANGER: Color32 = Color32::from_rgb(0xe5, 0x64, 0x5f);

// ---- global style --------------------------------------------------------------------------

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        style.visuals = visuals();

        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size = vec2(40.0, 28.0);
        style.spacing.slider_width = 180.0;
        style.spacing.window_margin = Margin::same(20);

        style.text_styles = [
            (TextStyle::Heading, FontId::new(18.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
    });
}

fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG_PANEL;
    v.window_fill = BG_RAISED;
    v.window_stroke = Stroke::new(1.0_f32, BORDER_LIGHT);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(10);
    v.window_shadow = Shadow {
        offset: [0, 14],
        blur: 36,
        spread: 0,
        color: Color32::from_black_alpha(170),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    v.extreme_bg_color = BG_DEEP;
    v.faint_bg_color = BG_RAISED;
    v.code_bg_color = BG_DEEP;
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = SELECT_FILL;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.slider_trailing_fill = true;

    let r = CornerRadius::same(8);
    let w = &mut v.widgets;

    w.noninteractive.bg_fill = BG_PANEL;
    w.noninteractive.weak_bg_fill = BG_PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = BG_CONTROL;
    w.inactive.weak_bg_fill = BG_CONTROL;
    w.inactive.bg_stroke = Stroke::NONE;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = BG_HOVER;
    w.hovered.weak_bg_fill = BG_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_LIGHT);
    w.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    w.hovered.corner_radius = r;

    w.active.bg_fill = BG_ACTIVE;
    w.active.weak_bg_fill = BG_ACTIVE;
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    w.active.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    w.active.corner_radius = r;

    w.open.bg_fill = BG_HOVER;
    w.open.weak_bg_fill = BG_HOVER;
    w.open.bg_stroke = Stroke::new(1.0_f32, BORDER_LIGHT);
    w.open.fg_stroke = Stroke::new(1.0_f32, TEXT_BRIGHT);
    w.open.corner_radius = r;
    v
}

// ---- icons ---------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Plus,
    Cross,
    Export,
    Trash,
    Menu,
}

pub fn paint_icon(painter: &egui::Painter, icon: Icon, c: Pos2, size: f32, color: Color32) {
    let s = size;
    let st = Stroke::new(1.7_f32, color);
    let p = |x: f32, y: f32| pos2(c.x + x * s, c.y + y * s);
    let line = |a: Pos2, b: Pos2| {
        painter.line_segment([a, b], st);
    };
    match icon {
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![p(-0.32, -0.5), p(-0.32, 0.5), p(0.5, 0.0)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            for x in [-0.28_f32, 0.28] {
                painter.rect_filled(
                    Rect::from_center_size(p(x, 0.0), vec2(0.3 * s, 1.0 * s)),
                    CornerRadius::same(1),
                    color,
                );
            }
        }
        Icon::Plus => {
            line(p(-0.5, 0.0), p(0.5, 0.0));
            line(p(0.0, -0.5), p(0.0, 0.5));
        }
        Icon::Cross => {
            line(p(-0.4, -0.4), p(0.4, 0.4));
            line(p(-0.4, 0.4), p(0.4, -0.4));
        }
        Icon::Export => {
            line(p(0.0, -0.55), p(0.0, 0.25));
            painter.add(egui::Shape::line(
                vec![p(-0.3, -0.05), p(0.0, 0.25), p(0.3, -0.05)],
                st,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.5, 0.2), p(-0.5, 0.55), p(0.5, 0.55), p(0.5, 0.2)],
                st,
            ));
        }
        Icon::Trash => {
            line(p(-0.5, -0.3), p(0.5, -0.3));
            painter.add(egui::Shape::line(
                vec![p(-0.15, -0.3), p(-0.15, -0.5), p(0.15, -0.5), p(0.15, -0.3)],
                st,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.38, -0.2), p(-0.3, 0.55), p(0.3, 0.55), p(0.38, -0.2)],
                st,
            ));
        }
        Icon::Menu => {
            line(p(-0.5, -0.35), p(0.5, -0.35));
            line(p(-0.5, 0.0), p(0.5, 0.0));
            line(p(-0.5, 0.35), p(0.5, 0.35));
        }
    }
}

// ---- buttons -------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// solid accent: the one main action of a view
    Primary,
    /// quiet filled button
    Ghost,
    /// text only, for secondary actions
    Quiet,
    /// text only, turns red on hover
    Danger,
}

pub fn button(
    ui: &mut Ui,
    label: &str,
    kind: Kind,
    icon: Option<Icon>,
    full_width: bool,
    enabled: bool,
) -> Response {
    let height = if kind == Kind::Primary { 38.0 } else { 32.0 };
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let icon_w = if icon.is_some() { 22.0 } else { 0.0 };
    let content_w = galley.size().x + icon_w;
    let width = if full_width {
        ui.available_width()
    } else {
        content_w + 32.0
    };
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled { Sense::click() } else { Sense::hover() },
    );

    let hot = enabled && resp.hovered();
    let down = enabled && resp.is_pointer_button_down_on();
    let painter = ui.painter();
    let radius = CornerRadius::same(10);
    let text_color;

    if !enabled {
        if kind != Kind::Quiet && kind != Kind::Danger {
            painter.rect_filled(rect, radius, BG_CONTROL);
        }
        text_color = TEXT_FAINT;
    } else {
        match kind {
            Kind::Primary => {
                let fill = if down {
                    ACCENT_DOWN
                } else if hot {
                    ACCENT_HOT
                } else {
                    ACCENT
                };
                painter.rect_filled(rect, radius, fill);
                text_color = ON_ACCENT;
            }
            Kind::Ghost => {
                let fill = if down {
                    BG_ACTIVE
                } else if hot {
                    BG_HOVER
                } else {
                    BG_CONTROL
                };
                painter.rect_filled(rect, radius, fill);
                text_color = if hot { TEXT_BRIGHT } else { TEXT };
            }
            Kind::Quiet => {
                if hot {
                    painter.rect_filled(rect, radius, BG_CONTROL);
                }
                text_color = if hot { TEXT_BRIGHT } else { TEXT_DIM };
            }
            Kind::Danger => {
                if hot {
                    painter.rect_filled(
                        rect,
                        radius,
                        Color32::from_rgba_unmultiplied(0xe5, 0x64, 0x5f, 36),
                    );
                }
                text_color = if hot { DANGER } else { TEXT_DIM };
            }
        }
    }

    let start_x = rect.center().x - content_w / 2.0;
    if let Some(icon) = icon {
        paint_icon(
            painter,
            icon,
            pos2(start_x + 7.0, rect.center().y),
            13.0,
            text_color,
        );
    }
    painter.text(
        pos2(start_x + icon_w, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        text_color,
    );
    resp
}

/// Round accent button with an icon (the play button).
pub fn round_button(ui: &mut Ui, icon: Icon, diameter: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(diameter, diameter), Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        ACCENT_DOWN
    } else if resp.hovered() {
        ACCENT_HOT
    } else {
        ACCENT
    };
    let painter = ui.painter();
    painter.circle_filled(rect.center(), diameter / 2.0, fill);
    let nudge = if icon == Icon::Play { 1.5 } else { 0.0 };
    paint_icon(
        painter,
        icon,
        rect.center() + vec2(nudge, 0.0),
        diameter * 0.36,
        ON_ACCENT,
    );
    resp
}

/// Small square button with just an icon.
pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let painter = ui.painter();
    if resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), BG_CONTROL);
    }
    paint_icon(
        painter,
        icon,
        rect.center(),
        size * 0.45,
        if resp.hovered() { TEXT_BRIGHT } else { TEXT_DIM },
    );
    resp
}

/// Pill-shaped switch between a few views. Returns the index that was clicked.
pub fn segmented(ui: &mut Ui, labels: &[&str], active: usize) -> Option<usize> {
    let font = FontId::proportional(12.5);
    let widths: Vec<f32> = labels
        .iter()
        .map(|l| {
            ui.painter()
                .layout_no_wrap((*l).to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
                + 28.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 32.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(16), BG_CONTROL);

    let mut clicked = None;
    let mut x = rect.left() + 3.0;
    for (i, label) in labels.iter().enumerate() {
        let seg = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(widths[i], 26.0));
        let resp = ui.interact(seg, ui.id().with(("segment", i)), Sense::click());
        let painter = ui.painter();
        if i == active {
            painter.rect_filled(seg, CornerRadius::same(13), ACCENT);
        } else if resp.hovered() {
            painter.rect_filled(seg, CornerRadius::same(13), BG_HOVER);
        }
        painter.text(
            seg.center(),
            Align2::CENTER_CENTER,
            *label,
            font.clone(),
            if i == active {
                ON_ACCENT
            } else if resp.hovered() {
                TEXT_BRIGHT
            } else {
                TEXT_DIM
            },
        );
        if resp.clicked() {
            clicked = Some(i);
        }
        x += widths[i];
    }
    clicked
}

/// Toggle switch with a label on its right. `changed()` is set when clicked.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), Color32::PLACEHOLDER);
    let (track_w, track_h) = (34.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(
        vec2(track_w + 10.0 + galley.size().x, 26.0),
        Sense::click(),
    );
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = Rect::from_min_size(
        pos2(rect.left(), rect.center().y - track_h / 2.0),
        vec2(track_w, track_h),
    );
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    let fill = Color32::from_rgb(
        lerp(BG_ACTIVE.r(), ACCENT.r()),
        lerp(BG_ACTIVE.g(), ACCENT.g()),
        lerp(BG_ACTIVE.b(), ACCENT.b()),
    );
    let painter = ui.painter();
    painter.rect_filled(track, CornerRadius::same(10), fill);
    let knob_x = egui::lerp(
        (track.left() + track_h / 2.0)..=(track.right() - track_h / 2.0),
        t,
    );
    painter.circle_filled(
        pos2(knob_x, track.center().y),
        track_h / 2.0 - 3.0,
        if *on { ON_ACCENT } else { TEXT },
    );
    painter.text(
        pos2(track.right() + 10.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        if resp.hovered() { TEXT_BRIGHT } else { TEXT },
    );
    resp
}

/// Small uppercase caption above a group of controls.
pub fn caption(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(10.5)
            .strong()
            .color(TEXT_DIM),
    );
}

/// Collapsible section with a small-caps title.
pub fn section<R>(ui: &mut Ui, title: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) {
    egui::CollapsingHeader::new(
        egui::RichText::new(title.to_uppercase())
            .size(11.0)
            .strong()
            .color(TEXT_DIM),
    )
    .id_salt(title)
    .default_open(default_open)
    .show(ui, |ui| {
        add(ui);
    });
}

/// Frame outline helper for thumbnails and previews.
pub fn outline(ui: &Ui, rect: Rect, color: Color32, width: f32) {
    ui.painter()
        .rect_stroke(rect, 0.0, Stroke::new(width, color), StrokeKind::Inside);
}
