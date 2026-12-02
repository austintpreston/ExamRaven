//! ExamRaven visual identity: palette, fonts, and small custom-drawn widgets
//! (gradient tiles, progress rings, nav icons) in an Apple-Music-like style.
use eframe::egui::{
    self,
    ecolor::Hsva,
    epaint::{Mesh, PathShape},
    pos2, vec2, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Margin, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, TextStyle, Ui,
};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub const BG: Color32 = Color32::from_rgb(11, 11, 15);
pub const SIDEBAR: Color32 = Color32::from_rgb(19, 19, 25);
pub const SURFACE: Color32 = Color32::from_rgb(27, 27, 35);
pub const SURFACE_HI: Color32 = Color32::from_rgb(38, 38, 49);
pub const HOVER: Color32 = Color32::from_rgb(50, 50, 64);
pub const STROKE: Color32 = Color32::from_rgb(44, 44, 56);
pub const TEXT: Color32 = Color32::from_rgb(245, 245, 247);
pub const TEXT_DIM: Color32 = Color32::from_rgb(152, 152, 168);
pub const ACCENT: Color32 = Color32::from_rgb(139, 92, 246);
pub const ACCENT_LIGHT: Color32 = Color32::from_rgb(177, 148, 255);
pub const PINK: Color32 = Color32::from_rgb(236, 72, 153);
pub const GOOD: Color32 = Color32::from_rgb(52, 199, 89);
pub const WARN: Color32 = Color32::from_rgb(255, 159, 10);
pub const BAD: Color32 = Color32::from_rgb(255, 69, 58);
pub const INFO: Color32 = Color32::from_rgb(10, 132, 255);

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = SURFACE;
    v.extreme_bg_color = Color32::from_rgb(20, 20, 27);
    v.faint_bg_color = SURFACE;
    v.window_corner_radius = CornerRadius::same(16);
    v.window_stroke = Stroke::new(1.0_f32, STROKE);
    v.hyperlink_color = ACCENT_LIGHT;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.5);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_LIGHT);
    let r = CornerRadius::same(12);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, STROKE);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.corner_radius = r;
    for (wv, fill) in [
        (&mut w.inactive, SURFACE_HI),
        (&mut w.hovered, HOVER),
        (&mut w.active, Color32::from_rgb(64, 64, 82)),
    ] {
        wv.bg_fill = fill;
        wv.weak_bg_fill = fill;
        wv.bg_stroke = Stroke::NONE;
        wv.fg_stroke = Stroke::new(1.0_f32, TEXT);
        wv.corner_radius = r;
    }
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(70, 70, 88));
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(16.0, 9.0);
        s.spacing.interact_size.y = 34.0;
        s.text_styles.insert(
            TextStyle::Heading,
            FontId::new(30.0, FontFamily::Proportional),
        );
        s.text_styles
            .insert(TextStyle::Body, FontId::new(15.0, FontFamily::Proportional));
        s.text_styles.insert(
            TextStyle::Button,
            FontId::new(15.0, FontFamily::Proportional),
        );
        s.text_styles.insert(
            TextStyle::Small,
            FontId::new(12.5, FontFamily::Proportional),
        );
    });
}

/// Use the system's SF font when it's there and parses; otherwise keep egui's built-in fonts.
pub fn fonts(ctx: &egui::Context) {
    let mut candidates: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("EXAMRAVEN_FONT") {
        candidates.push(p);
    }
    candidates.push("/System/Library/Fonts/SFNS.ttf".into());
    for path in candidates {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if ab_glyph::FontVec::try_from_vec_and_index(bytes.clone(), 0).is_err() {
            continue; // never hand egui a font it can't parse (it would panic)
        }
        let mut defs = FontDefinitions::default();
        defs.font_data.insert(
            "ui-font".into(),
            std::sync::Arc::new(FontData::from_owned(bytes)),
        );
        if let Some(f) = defs.families.get_mut(&FontFamily::Proportional) {
            f.insert(0, "ui-font".into());
        }
        ctx.set_fonts(defs);
        return;
    }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t)
}

/// Stable gradient colours for a topic, so every topic has its own "album art".
pub fn topic_colors(id: &str) -> (Color32, Color32) {
    let h = (crate::model::fnv(id.as_bytes()) % 360) as f32 / 360.0;
    let a: Color32 = Hsva::new(h, 0.66, 0.72, 1.0).into();
    let b: Color32 = Hsva::new((h + 0.09) % 1.0, 0.86, 0.34, 1.0).into();
    (a, b)
}

/// Rounded rectangle filled with a diagonal gradient (mesh fan: exact for linear gradients).
pub fn gradient_rrect(painter: &Painter, rect: Rect, radius: f32, c1: Color32, c2: Color32) {
    painter.rect_filled(rect, CornerRadius::same(radius as u8), mix(c1, c2, 0.5));
    let rect = rect.shrink(0.75);
    let r = (radius - 0.75).max(0.0);
    let grad = |p: Pos2| {
        let t = ((p.x - rect.min.x) / rect.width().max(1.0)
            + (p.y - rect.min.y) / rect.height().max(1.0))
            / 2.0;
        mix(c1, c2, t.clamp(0.0, 1.0))
    };
    let mut pts: Vec<Pos2> = Vec::new();
    let corners = [
        (pos2(rect.min.x + r, rect.min.y + r), PI),
        (pos2(rect.max.x - r, rect.min.y + r), PI * 1.5),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0),
        (pos2(rect.min.x + r, rect.max.y - r), FRAC_PI_2),
    ];
    for (c, start) in corners {
        for i in 0..=10 {
            let a = start + FRAC_PI_2 * (i as f32 / 10.0);
            pts.push(c + vec2(a.cos(), a.sin()) * r);
        }
    }
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.center(), grad(rect.center()));
    for p in &pts {
        mesh.colored_vertex(*p, grad(*p));
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    painter.add(Shape::mesh(mesh));
}

pub fn ring(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    width: f32,
    value: f32,
    track: Color32,
    color: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(width, track));
    let value = value.clamp(0.0, 1.0);
    if value < 0.005 {
        return;
    }
    let n = ((72.0 * value).ceil() as usize).max(2);
    let pt = |a: f32| center + vec2(a.cos(), a.sin()) * radius;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| pt(-FRAC_PI_2 + TAU * value * (i as f32 / n as f32)))
        .collect();
    painter.add(PathShape::line(pts.clone(), Stroke::new(width, color)));
    painter.circle_filled(pts[0], width / 2.0, color);
    painter.circle_filled(pts[n], width / 2.0, color);
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Home,
    Grid,
    Chat,
    Folder,
    Gear,
    Play,
}

pub fn icon(p: &Painter, c: Pos2, s: f32, col: Color32, kind: Icon) {
    let poly = |pts: Vec<Pos2>| {
        p.add(Shape::convex_polygon(pts, col, Stroke::NONE));
    };
    let rr = |r: Rect, k: f32| p.rect_filled(r, CornerRadius::same(k as u8), col);
    match kind {
        Icon::Home => {
            poly(vec![
                c + vec2(-0.62 * s, -0.02 * s),
                c + vec2(0.0, -0.58 * s),
                c + vec2(0.62 * s, -0.02 * s),
            ]);
            rr(
                Rect::from_center_size(c + vec2(0.0, 0.26 * s), vec2(0.78 * s, 0.56 * s)),
                0.08 * s,
            );
        }
        Icon::Grid => {
            let q = 0.40 * s;
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                rr(
                    Rect::from_center_size(c + vec2(dx * 0.26 * s, dy * 0.26 * s), vec2(q, q)),
                    0.1 * s,
                );
            }
        }
        Icon::Chat => {
            p.circle_filled(c + vec2(0.0, -0.06 * s), 0.52 * s, col);
            poly(vec![
                c + vec2(-0.40 * s, 0.30 * s),
                c + vec2(-0.56 * s, 0.62 * s),
                c + vec2(-0.08 * s, 0.44 * s),
            ]);
        }
        Icon::Folder => {
            rr(
                Rect::from_center_size(c + vec2(0.0, 0.12 * s), vec2(1.1 * s, 0.76 * s)),
                0.12 * s,
            );
            rr(
                Rect::from_min_size(c + vec2(-0.55 * s, -0.42 * s), vec2(0.5 * s, 0.3 * s)),
                0.1 * s,
            );
        }
        Icon::Gear => {
            p.circle_stroke(c, 0.30 * s, Stroke::new(0.2 * s, col));
            for i in 0..8 {
                let a = TAU * i as f32 / 8.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment(
                    [c + d * 0.42 * s, c + d * 0.62 * s],
                    Stroke::new(0.2 * s, col),
                );
            }
        }
        Icon::Play => poly(vec![
            c + vec2(-0.32 * s, -0.5 * s),
            c + vec2(-0.32 * s, 0.5 * s),
            c + vec2(0.56 * s, 0.0),
        ]),
    }
}

pub fn nav_item(ui: &mut Ui, ic: Icon, label: &str, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::same(10), ACCENT.gamma_multiply(0.24));
    } else if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(10), SURFACE_HI);
    }
    let col = if selected { ACCENT_LIGHT } else { TEXT };
    icon(p, pos2(rect.min.x + 22.0, rect.center().y), 17.0, col, ic);
    p.text(
        pos2(rect.min.x + 46.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(15.0, FontFamily::Proportional),
        col,
    );
    resp
}

pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).size(15.0).color(Color32::WHITE))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(255))
        .min_size(vec2(0.0, 38.0))
}

pub fn secondary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).size(15.0).color(TEXT))
        .fill(SURFACE_HI)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(255))
        .min_size(vec2(0.0, 38.0))
}

pub fn tinted(text: impl Into<String>, color: Color32) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).size(15.0).color(color))
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(255))
        .min_size(vec2(0.0, 38.0))
}

pub fn chip(ui: &mut Ui, text: &str, color: Color32) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::new(12.5, FontFamily::Proportional),
        color,
    );
    let (rect, _) = ui.allocate_exact_size(galley.size() + vec2(20.0, 8.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(255), color.gamma_multiply(0.18));
    ui.painter()
        .galley(rect.center() - galley.size() / 2.0, galley, color);
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::same(18))
        .stroke(Stroke::new(1.0_f32, STROKE))
        .show(ui, add)
}

pub fn title(ui: &mut Ui, text: &str, sub: &str) {
    ui.label(RichText::new(text).size(32.0).strong().color(TEXT));
    if !sub.is_empty() {
        ui.label(RichText::new(sub).size(15.0).color(TEXT_DIM));
    }
    ui.add_space(6.0);
}

pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(22.0);
    ui.label(RichText::new(text).size(21.0).strong().color(TEXT));
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(TEXT_DIM)
}

pub fn bar(ui: &mut Ui, value: f32, height: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let r = CornerRadius::same(255);
    ui.painter().rect_filled(rect, r, SURFACE_HI);
    let w = rect.width() * value.clamp(0.0, 1.0);
    if w > 1.0 {
        ui.painter().rect_filled(
            Rect::from_min_size(rect.min, vec2(w.max(height), height)),
            r,
            color,
        );
    }
}

pub fn action_card(ui: &mut Ui, title: &str, sub: &str, color: Color32, enabled: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 84.0), Sense::click());
    let p = ui.painter();
    let fill = if resp.hovered() && enabled {
        SURFACE_HI
    } else {
        SURFACE
    };
    p.rect_filled(rect, CornerRadius::same(16), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(16),
        Stroke::new(1.0_f32, STROKE),
        egui::StrokeKind::Inside,
    );
    let c = pos2(rect.min.x + 40.0, rect.center().y);
    p.circle_filled(
        c,
        23.0,
        if enabled {
            color
        } else {
            color.gamma_multiply(0.35)
        },
    );
    icon(p, c + vec2(1.5, 0.0), 15.0, Color32::WHITE, Icon::Play);
    let tc = if enabled { TEXT } else { TEXT_DIM };
    p.text(
        pos2(rect.min.x + 78.0, rect.center().y - 11.0),
        Align2::LEFT_CENTER,
        title,
        FontId::new(16.0, FontFamily::Proportional),
        tc,
    );
    p.text(
        pos2(rect.min.x + 78.0, rect.center().y + 11.0),
        Align2::LEFT_CENTER,
        sub,
        FontId::new(12.5, FontFamily::Proportional),
        TEXT_DIM,
    );
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// state: 0 = normal, 1 = correct, 2 = your wrong pick, 3 = dimmed
pub fn choice_row(ui: &mut Ui, n: usize, text: &str, state: u8) -> Response {
    let w = ui.available_width();
    let col = if state == 3 { TEXT_DIM } else { TEXT };
    let galley = ui.painter().layout(
        text.to_string(),
        FontId::new(16.5, FontFamily::Proportional),
        col,
        w - 92.0,
    );
    let h = (galley.size().y + 28.0).max(58.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let p = ui.painter();
    let (fill, stroke) = match state {
        1 => (GOOD.gamma_multiply(0.16), Stroke::new(1.5_f32, GOOD)),
        2 => (BAD.gamma_multiply(0.16), Stroke::new(1.5_f32, BAD)),
        _ if resp.hovered() => (SURFACE_HI, Stroke::new(1.5_f32, ACCENT)),
        _ => (SURFACE, Stroke::new(1.0_f32, STROKE)),
    };
    p.rect_filled(rect, CornerRadius::same(14), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(14),
        stroke,
        egui::StrokeKind::Inside,
    );
    let c = pos2(rect.min.x + 34.0, rect.center().y);
    let badge = match state {
        1 => GOOD,
        2 => BAD,
        _ => SURFACE_HI,
    };
    p.circle_filled(c, 15.0, badge);
    p.text(
        c,
        Align2::CENTER_CENTER,
        n.to_string(),
        FontId::new(14.0, FontFamily::Proportional),
        TEXT,
    );
    let top = rect.center().y - galley.size().y / 2.0;
    p.galley(pos2(rect.min.x + 66.0, top), galley, col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn ellipsize(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars()
                .take(max.saturating_sub(1))
                .collect::<String>()
                .trim_end()
        )
    }
}
