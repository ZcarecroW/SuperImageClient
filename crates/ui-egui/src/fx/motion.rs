// region: toggle
//! Motion: an animated switch, page transitions, popover/modal opening, an animated
//! accordion, toasts, and the reduced-motion switch.

use egui::emath::TSTransform;
use egui::{
    Align2, Area, Color32, Context, CornerRadius, FontId, Id, LayerId, Order, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
    Vec2, WidgetInfo, pos2, vec2,
};

use super::foundations::{FxTokens, ease_out_strong, ease_standard, fade, mix_oklab};
use super::typography::{TypeScale, layout};

/// Paint a switch at animation position `on` 0..1 (track colour mixed in OKLab, knob eased).
pub fn paint_switch(painter: &egui::Painter, track: Rect, on: f32, hover: f32, focus: bool, fx: &FxTokens) {
    let off_fill = fx.control.lerp_to_gamma(fx.hairline_strong.blend(fx.control), 0.6 + 0.4 * hover);
    let fill = mix_oklab(off_fill, fx.accent, on);
    let radius = CornerRadius::same((track.height() / 2.0) as u8);
    painter.rect(track, radius, fill, Stroke::new(1.0, fade(fx.hairline_strong, 1.0 - on)), StrokeKind::Inside);
    let r = track.height() / 2.0 - 2.5;
    let x = egui::lerp(track.left() + 2.5 + r..=track.right() - 2.5 - r, on);
    let knob = pos2(x, track.center().y);
    painter.add(
        egui::Shadow { offset: [0, 1], blur: 3, spread: 0, color: fade(Color32::BLACK, 0.3) }
            .as_shape(Rect::from_center_size(knob, Vec2::splat(2.0 * r)), CornerRadius::same(r as u8)),
    );
    painter.circle_filled(knob, r, Color32::WHITE);
    if focus {
        painter.rect_stroke(track.expand(2.0), CornerRadius::same(radius.nw + 2), Stroke::new(2.0, fx.focus), StrokeKind::Outside);
    }
}

/// An on/off switch with its label; the whole row is the hit target.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str, fx: &FxTokens) -> Response {
    let track_size = vec2(30.0, 18.0);
    let galley = layout(ui.painter(), label, TypeScale::COMPACT.body, fx.ink, f32::INFINITY);
    let size = vec2(track_size.x + 8.0 + galley.size().x, track_size.y.max(galley.size().y));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let m = &fx.motion;
    let t = ui.ctx().animate_bool_with_time_and_easing(response.id, *on, m.popover, ease_standard);
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), m.hover_in);
    let track = Rect::from_min_size(pos2(rect.left(), rect.center().y - track_size.y / 2.0), track_size);
    paint_switch(ui.painter(), track, t, hover, response.has_focus(), fx);
    ui.painter().galley(pos2(track.right() + 8.0, rect.center().y - galley.size().y / 2.0), galley, fx.ink);
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Switch, enabled, *on, label));
    response
}
// endregion: toggle

// region: transformed
/// Draws what `paint` paints with `transform` applied (a press scale, a hover lift), without
/// a child scope. `Ui::with_visual_transform` wraps its closure in a scope, which adds an empty
/// item to the parent layout: after `allocate_exact_size` that is a second item gap, and in
/// `horizontal_wrapped` rows it starts a new line half a control lower, a staircase.
pub fn paint_transformed<R>(ui: &mut Ui, transform: TSTransform, paint: impl FnOnce(&mut Ui) -> R) -> R {
    let layer = ui.layer_id();
    let start = ui.ctx().graphics(|layers| layers.get(layer).map_or(egui::layers::ShapeIdx(0), |list| list.next_idx()));
    let result = paint(ui);
    ui.ctx().graphics_mut(|layers| {
        let list = layers.entry(layer);
        let end = list.next_idx();
        list.transform_range(start, end, transform);
    });
    result
}
// endregion: transformed

// region: page
/// Page transition: when `page` changes, the new page fades in and rises by `fx.motion.shift`
/// points over `fx.motion.reveal`. Interrupting it mid-way continues from where it is.
pub fn page_transition<R>(ui: &mut Ui, id: Id, page: u64, fx: &FxTokens, add: impl FnOnce(&mut Ui) -> R) -> R {
    // Count page changes; animate_value_with_time runs from the old count to the new one,
    // so its distance from the target is "how much of the change is left".
    let (count, last) = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || (0u64, page)));
    let count = if last == page { count } else { count + 1 };
    ui.data_mut(|d| d.insert_temp(id, (count, page)));
    let animated = ui.ctx().animate_value_with_time(id.with("t"), count as f32, fx.motion.reveal);
    let t = ease_out_strong(1.0 - (count as f32 - animated).clamp(0.0, 1.0));
    let transform = TSTransform::from_translation(vec2(0.0, (1.0 - t) * fx.motion.shift));
    ui.with_visual_transform(transform, |ui| {
        ui.multiply_opacity(t);
        add(ui)
    })
    .inner
}
// endregion: page

// region: popover
/// Scale `layer` around `origin` and move it by `shift`, after its shapes are tessellated and
/// snapped: the end state (scale 1, no shift) is pixel-identical to an unanimated layer.
pub fn transform_layer(ctx: &Context, layer: LayerId, origin: Pos2, scale: f32, shift: Vec2) {
    let o = origin.to_vec2();
    let transform = TSTransform::from_translation(o + shift) * TSTransform::from_scaling(scale) * TSTransform::from_translation(-o);
    ctx.transform_layer_shapes_after_rounding(layer, transform);
}

/// A raised frame with stacked shadows painted underneath, in the same layer (a reserved
/// shape slot is filled once the frame's size is known).
pub fn elevated_frame<R>(ui: &mut Ui, shadows: &[egui::Shadow], margin: i8, fx: &FxTokens, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let radius = CornerRadius::same(fx.radius.popover);
    let slot = ui.painter().add(Shape::Noop);
    let frame = egui::Frame::new().fill(fx.raised).corner_radius(radius).inner_margin(margin).stroke(Stroke::new(1.0, fx.hairline_strong));
    let inner = frame.show(ui, add);
    let rect = inner.response.rect;
    let layers: Vec<Shape> = shadows.iter().map(|s| s.as_shape(rect, radius).into()).collect();
    ui.painter().set(slot, Shape::Vec(layers));
    inner
}

/// A popover that fades in and grows from `fx.motion.popover_scale` (anchored at its top
/// centre) over `fx.motion.popover`, and animates out when `open` turns false.
pub fn popover<R>(ctx: &Context, id: Id, open: bool, anchor: Pos2, name: &str, fx: &FxTokens, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let m = &fx.motion;
    let t = ctx.animate_bool_with_time_and_easing(id, open, m.popover, ease_out_strong);
    if t <= 0.0 {
        return None;
    }
    let shown = Area::new(id).order(Order::Foreground).fixed_pos(anchor).fade_in(false).accessible_name(name).show(ctx, |ui| {
        ui.multiply_opacity(t);
        elevated_frame(ui, &fx.elevation.popover, 12, fx, add)
    });
    let rect = shown.inner.response.rect;
    let scale = egui::lerp(m.popover_scale..=1.0, t);
    transform_layer(ctx, shown.response.layer_id, pos2(rect.center().x, rect.top()), scale, Vec2::ZERO);
    Some(shown.inner.inner)
}

/// A modal dialog: the backdrop fades in; the dialog fades in, rises and grows from 0.96 with
/// the strong ease-out over `fx.motion.reveal`. Escape or a click on the backdrop asks to close.
/// Returns `(content, close_requested)` while visible.
pub fn modal<R>(ctx: &Context, id: Id, open: bool, title: &str, fx: &FxTokens, add: impl FnOnce(&mut Ui) -> R) -> Option<(R, bool)> {
    let m = &fx.motion;
    let t = ctx.animate_bool_with_time_and_easing(id, open, m.reveal, ease_out_strong);
    if t <= 0.0 {
        return None;
    }
    let screen = ctx.content_rect();
    let backdrop = Area::new(id.with("backdrop")).order(Order::Foreground).fixed_pos(screen.min).fade_in(false).show(ctx, |ui| {
        ui.painter().rect_filled(screen, CornerRadius::ZERO, fade(fx.backdrop, t));
        ui.allocate_rect(screen, Sense::click())
    });
    let shown = Area::new(id)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .fade_in(false)
        .accessible_name(title)
        .role(egui::Role::Dialog)
        .show(ctx, |ui| {
            ui.multiply_opacity(t);
            elevated_frame(ui, &fx.elevation.dialog, 20, fx, |ui| {
                ui.set_width(380.0);
                super::typography::label(ui, title, TypeScale::COMPACT.title, fx.ink);
                ui.add_space(8.0);
                add(ui)
            })
        });
    let dialog = shown.inner.response.rect;
    let scale = egui::lerp(m.popover_scale..=1.0, t);
    transform_layer(ctx, shown.response.layer_id, dialog.center(), scale, vec2(0.0, (1.0 - t) * m.shift));
    let close = open && (backdrop.inner.clicked() || ctx.input(|i| i.key_pressed(egui::Key::Escape)));
    Some((shown.inner.inner, close))
}
// endregion: popover

// region: accordion
/// An accordion section with a chevron that turns as it opens. The body height animates
/// through egui's `CollapsingState`, whose duration is the GLOBAL `Style::animation_time`
/// (set it from the tokens with [`apply_motion`]).
pub fn accordion<R>(ui: &mut Ui, id: Id, title: &str, fx: &FxTokens, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    let openness = state.openness(ui.ctx());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), fx.motion.hover_in);
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(fx.radius.control), fade(fx.hairline, hover));
    // Chevron: points right when closed, down when open.
    let c = pos2(rect.left() + 14.0, rect.center().y);
    let angle = openness * std::f32::consts::FRAC_PI_2;
    let rot = egui::emath::Rot2::from_angle(angle);
    let pts = [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)].map(|p| c + rot * p);
    painter.add(Shape::line(pts.to_vec(), Stroke::new(1.5, fx.ink_muted)));
    let galley = layout(painter, title, TypeScale::COMPACT.label, fx.ink, f32::INFINITY);
    painter.galley(pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, fx.ink);
    if response.has_focus() {
        painter.rect_stroke(rect, CornerRadius::same(fx.radius.control), Stroke::new(2.0, fx.focus), StrokeKind::Inside);
    }
    let open = state.is_open();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, open, title));
    let body = state.show_body_unindented(ui, |ui| {
        ui.multiply_opacity(openness);
        ui.add_space(4.0);
        let r = ui.indent(id.with("body"), add).inner;
        ui.add_space(4.0);
        r
    });
    body.map(|b| b.inner)
}
// endregion: accordion

// region: toast
/// One toast: text plus when it appeared.
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: Id,
    pub text: String,
    pub good: bool,
    pub born: f64,
}

/// How visible a toast is `age` seconds after it was born: eases in over `reveal`, stays,
/// eases out over `reveal` after `lifetime`. Computed from the age, not with `animate_bool`,
/// whose first call returns its target (a new toast would pop in instead of sliding).
pub fn toast_visibility(age: f32, lifetime: f32, reveal: f32) -> f32 {
    if reveal <= 0.0 {
        return if (0.0..lifetime).contains(&age) { 1.0 } else { 0.0 };
    }
    let t_in = ease_out_strong((age / reveal).clamp(0.0, 1.0));
    let t_out = 1.0 - ease_out_strong(((age - lifetime) / reveal).clamp(0.0, 1.0));
    t_in.min(t_out)
}

/// Show toasts stacked at the bottom right: each slides in from the right and fades over
/// `fx.motion.reveal`, stays `lifetime` seconds, then slides out and is removed.
/// Announced to screen readers through `Role::Alert`. Idle-friendly: while a toast just sits
/// there, it asks for one frame, at the moment it starts to leave.
pub fn toasts(ctx: &Context, list: &mut Vec<Toast>, lifetime: f32, fx: &FxTokens) {
    let now = ctx.input(|i| i.time);
    let m = &fx.motion;
    let mut y = ctx.content_rect().bottom() - 16.0;
    list.retain(|toast| {
        let age = (now - toast.born) as f32;
        if age >= lifetime + m.reveal {
            return false;
        }
        let t = toast_visibility(age, lifetime, m.reveal);
        if age < m.reveal || age >= lifetime {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after_secs(lifetime - age);
        }
        let shown = Area::new(toast.id)
            .order(Order::Tooltip)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, y - ctx.content_rect().bottom()))
            .fade_in(false)
            .interactable(false)
            .role(egui::Role::Alert)
            .accessible_name(&toast.text)
            .show(ctx, |ui| {
                ui.multiply_opacity(t);
                elevated_frame(ui, &fx.elevation.popover, 12, fx, |ui| {
                    ui.horizontal(|ui| {
                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 4.0, if toast.good { fx.good } else { fx.bad });
                        super::typography::label(ui, &toast.text, TypeScale::COMPACT.body, fx.ink);
                    });
                })
            });
        let rect = shown.response.rect;
        let slide = vec2((1.0 - t) * 3.0 * m.shift, 0.0);
        transform_layer(ctx, shown.response.layer_id, rect.center(), 1.0, slide);
        y -= (rect.height() + 8.0) * t;
        true
    });
}
// endregion: toast

// region: reduced
/// Install the motion tokens into egui itself: the global `animation_time` drives stock
/// animations (CollapsingState, Area fade-in, scroll-bar fades). 0 = reduced motion.
pub fn apply_motion(ctx: &Context, fx: &FxTokens) {
    let time = if fx.motion.is_reduced() { 0.0 } else { fx.motion.reveal * 0.6 };
    ctx.all_styles_mut(|style| style.animation_time = time);
}

/// A "Reduce motion" switch for the settings page. Returns true when it changed.
pub fn reduced_motion_switch(ui: &mut Ui, reduce: &mut bool, fx: &FxTokens) -> bool {
    switch(ui, reduce, "Reduce motion", fx).changed()
}

/// Paint text with a fixed font (used by previews).
pub fn note(ui: &Ui, pos: Pos2, text: &str, color: Color32) {
    ui.painter().text(pos, Align2::LEFT_TOP, text, FontId::proportional(11.0), color);
}

/// A child ui at `rect` (helper for previews and page bodies).
pub fn child(ui: &mut Ui, rect: Rect) -> Ui {
    ui.new_child(UiBuilder::new().max_rect(rect))
}
// endregion: reduced
