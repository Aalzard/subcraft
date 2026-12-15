//! Pen presentation: canvas coordinates and hit testing only. Editing/raster/history live in app.
use egui::{Color32, Pos2, Stroke, Ui};
use glam::Vec2;
use subcraft_app::pen::{Handle, PenHit};
use subcraft_doc::PenPath;
use crate::{state::{Tool, UiState}, theme};
use crate::widgets::{prop_row_reset, reset_on, slider_row_reset};

/// Painter's path snapping (the magnet menu): new and moved points jump to the model's
/// vertices, edges or edge centres near the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenSnap {
    pub vertices: bool,
    pub edges: bool,
    pub edge_centres: bool,
    /// Ctrl's angle snapping step when adding a point, in degrees (Painter's Angle snapping
    /// settings).
    pub angle_deg: f32,
}

impl Default for PenSnap {
    fn default() -> Self {
        Self { vertices: false, edges: false, edge_centres: false, angle_deg: 15.0 }
    }
}

impl PenSnap {
    pub const ANGLE: std::ops::RangeInclusive<f32> = 1.0..=90.0;

    pub fn any(&self) -> bool {
        self.vertices || self.edges || self.edge_centres
    }

    /// The angle step in radians, kept in range.
    pub fn angle(&self) -> f32 {
        let deg = if self.angle_deg.is_finite() { self.angle_deg.clamp(*Self::ANGLE.start(), *Self::ANGLE.end()) } else { 15.0 };
        deg.to_radians()
    }
}

/// How close (screen points) the pointer must be to a snap target.
pub const SNAP_RADIUS: f32 = 10.0;

/// The snap target for `pointer` on the triangle whose corners are `tri` on screen: the
/// nearest enabled corner or edge centre within [`SNAP_RADIUS`], else the nearest point on an
/// edge within it (Snap to edges); `None` when nothing is close enough.
pub fn snap_to_triangle(pointer: Pos2, tri: [Pos2; 3], snap: PenSnap) -> Option<Pos2> {
    let nearest = |points: &mut dyn Iterator<Item = Pos2>| {
        points.map(|q| (q.distance(pointer), q)).filter(|(d, _)| *d <= SNAP_RADIUS).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, q)| q)
    };
    let edges = [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])];
    let mut points = tri.iter().copied().filter(|_| snap.vertices).chain(edges.iter().map(|(a, b)| a.lerp(*b, 0.5)).filter(|_| snap.edge_centres));
    if let Some(q) = nearest(&mut points) {
        return Some(q);
    }
    if !snap.edges {
        return None;
    }
    let mut on_edges = edges.iter().map(|&(a, b)| {
        let d = b - a;
        let t = if d.length_sq() > 1e-9 { ((pointer - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
        a + d * t
    });
    nearest(&mut on_edges)
}

#[derive(Clone, Copy)]
pub enum After { Action(subcraft_app::Action), Request(crate::dialogs::Pending) }

pub fn hit(path: &PenPath, selected: Option<subcraft_core::AnchorId>, pointer: Pos2, map: impl Fn(Vec2) -> Option<Pos2>) -> Option<PenHit> {
    let mut best = None; let mut distance = 9.0;
    for a in &path.anchors {
        let mut candidates = vec![(Handle::Anchor, a.position)];
        if selected == Some(a.id) {
            if a.incoming.length_squared() > 1e-10 { candidates.push((Handle::Incoming, a.position + a.incoming)); }
            if a.outgoing.length_squared() > 1e-10 { candidates.push((Handle::Outgoing, a.position + a.outgoing)); }
        }
        for (handle, uv) in candidates {
            if let Some(p) = map(uv) && p.distance(pointer) < distance {
                distance = p.distance(pointer); best = Some(PenHit { anchor: a.id, handle });
            }
        }
    }
    best
}

/// The curve point nearest `pointer` within a few points on screen: segment and curve
/// parameter. Segments are sampled finely enough for a click on the visible curve.
pub fn curve_hit(path: &PenPath, pointer: Pos2, map: impl Fn(Vec2) -> Option<Pos2>) -> Option<(usize, f32)> {
    const STEPS: usize = 32;
    let mut best: Option<(f32, usize, f32)> = None;
    for seg in 0..path.segment_count() {
        let Some([p0, p1, p2, p3]) = path.segment(seg) else { continue };
        let at = |t: f32| {
            let u = 1.0 - t;
            p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t)
        };
        let mut prev: Option<(Pos2, f32)> = None;
        for k in 0..=STEPS {
            let t = k as f32 / STEPS as f32;
            let Some(s) = map(at(t)) else { prev = None; continue };
            if let Some((a, ta)) = prev {
                let d = s - a;
                let f = if d.length_sq() > 1e-6 { ((pointer - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                let dist = pointer.distance(a + d * f);
                if dist <= 6.0 && best.is_none_or(|b| dist < b.0) {
                    best = Some((dist, seg, ta + (t - ta) * f));
                }
            }
            prev = Some((s, t));
        }
    }
    best.map(|(_, seg, t)| (seg, t))
}

/// The path, its points and the main selected point's tangents. `selected` lists every selected
/// point, the main one first.
/// Painter's path display settings: how paths are drawn over the views.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenDisplay {
    /// Show the paths and their points at all (Show / hide viewport interface).
    pub show: bool,
    /// Radius of the points, in screen points.
    pub handle_size: f32,
    /// Width of the selected path's line.
    pub path_width: f32,
    /// Colour of the selected path; `None` is the theme's accent.
    pub path_color: Option<Color32>,
    /// Colour of the other paths of the texture set (drawn thinner, without points).
    pub unselected_color: Color32,
    /// Short ticks across the path (its normal on screen).
    pub normals: bool,
    /// Tangent handles of the selected point.
    pub tangents: bool,
    /// Arrows along the path showing its direction.
    pub direction: bool,
}

impl Default for PenDisplay {
    fn default() -> Self {
        Self {
            show: true,
            handle_size: 4.5,
            path_width: 1.5,
            path_color: None,
            unselected_color: Color32::from_rgba_unmultiplied(190, 190, 190, 150),
            normals: false,
            tangents: true,
            direction: false,
        }
    }
}

impl PenDisplay {
    pub const HANDLE_SIZE: std::ops::RangeInclusive<f32> = 2.0..=10.0;
    pub const PATH_WIDTH: std::ops::RangeInclusive<f32> = 0.5..=6.0;

    pub fn color(&self) -> Color32 {
        self.path_color.unwrap_or_else(theme::ACCENT)
    }
}

/// Direction arrows: one at the middle of each screen segment run, `size` points long.
pub fn direction_marks(points: &[Pos2], every: f32, size: f32) -> Vec<[Pos2; 3]> {
    let mut marks = Vec::new();
    let mut travelled = every * 0.5;
    for w in points.windows(2) {
        let d = w[1] - w[0];
        let len = d.length();
        if len < 1e-3 {
            continue;
        }
        let dir = d / len;
        let mut s = travelled;
        while s <= len {
            let tip = w[0] + dir * s;
            let back = tip - dir * size;
            let side = egui::vec2(-dir.y, dir.x) * (size * 0.5);
            marks.push([tip, back + side, back - side]);
            s += every;
        }
        travelled = s - len;
    }
    marks
}

/// The other paths of the texture set: a thin line in the unselected colour.
pub fn draw_unselected(painter: &egui::Painter, path: &PenPath, display: &PenDisplay, map: impl Fn(Vec2) -> Option<Pos2>) {
    if !display.show {
        return;
    }
    if let Ok(points) = path.polyline(0.004) {
        for pair in points.windows(2) {
            if let (Some(a), Some(b)) = (map(pair[0]), map(pair[1])) { painter.line_segment([a, b], Stroke::new((display.path_width * 0.7).max(0.5), display.unselected_color)); }
        }
    }
}

/// The on-screen line of a path whose stamps lie on the surface (stitches): a segment whose
/// curve leaves its UV island (a hidden sample, or a jump on screen) is drawn straight between
/// its two points, as the stamps run over the surface there, not through UV space. `None` for
/// other paths. A `None` entry breaks the line.
fn seam_aware_line(path: &PenPath, map: &impl Fn(Vec2) -> Option<Pos2>) -> Option<Vec<Option<Pos2>>> {
    const STEPS: usize = 32;
    if !path.stamp.is_some_and(|s| s.surface) || path.kind != subcraft_doc::PathKind::Paint {
        return None;
    }
    let mut line = Vec::new();
    for seg in 0..path.segment_count() {
        let Some([p0, p1, p2, p3]) = path.segment(seg) else { continue };
        let at = |t: f32| {
            let u = 1.0 - t;
            p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t)
        };
        let samples: Vec<Option<Pos2>> = (0..=STEPS).map(|k| map(at(k as f32 / STEPS as f32))).collect();
        let mut steps: Vec<f32> = samples.windows(2).filter_map(|w| Some(w[0]?.distance(w[1]?))).collect();
        steps.sort_by(f32::total_cmp);
        let whole = steps.len() == STEPS && steps[STEPS - 1] <= steps[STEPS / 2] * 6.0 + 8.0;
        if whole {
            line.extend(samples);
        } else if let (Some(a), Some(b)) = (samples[0], samples[STEPS]) {
            line.extend([Some(a), Some(b)]);
        } else {
            line.extend(samples);
            line.push(None);
        }
    }
    Some(line)
}

pub fn draw(painter: &egui::Painter, path: &PenPath, selected: &[subcraft_core::AnchorId], display: &PenDisplay, map: impl Fn(Vec2) -> Option<Pos2>) {
    if !display.show {
        return;
    }
    let color = display.color();
    if let Ok(points) = path.polyline(0.002) {
        let screen: Vec<Option<Pos2>> = match seam_aware_line(path, &map) {
            Some(line) => line,
            None => points.iter().map(|&p| map(p)).collect(),
        };
        for pair in screen.windows(2) {
            if let (Some(a), Some(b)) = (pair[0], pair[1]) { painter.line_segment([a, b], Stroke::new(display.path_width, color)); }
        }
        // Runs of visible points for the normal ticks and direction arrows.
        for run in screen.split(Option::is_none) {
            let run: Vec<Pos2> = run.iter().flatten().copied().collect();
            if display.normals {
                for w in run.windows(2).step_by(6) {
                    let d = (w[1] - w[0]).normalized();
                    let n = egui::vec2(-d.y, d.x) * 6.0;
                    painter.line_segment([w[0] - n, w[0] + n], Stroke::new(1.0, color.gamma_multiply(0.7)));
                }
            }
            if display.direction {
                for [tip, a, b] in direction_marks(&run, 60.0, 7.0) {
                    painter.add(egui::Shape::convex_polygon(vec![tip, a, b], color, Stroke::NONE));
                }
            }
        }
    }
    let radius = display.handle_size.clamp(*PenDisplay::HANDLE_SIZE.start(), *PenDisplay::HANDLE_SIZE.end());
    for a in &path.anchors {
        let Some(p) = map(a.position) else { continue; };
        if display.tangents && selected.first() == Some(&a.id) {
            for tangent in [a.incoming, a.outgoing] {
                if tangent.length_squared() > 1e-10 && let Some(q) = map(a.position + tangent) {
                    painter.line_segment([p, q], Stroke::new(1.0, theme::OVERLAY_TEXT_DIM));
                    painter.circle_filled(q, radius * 0.66, theme::OVERLAY_TEXT);
                    painter.circle_stroke(q, radius * 0.66, Stroke::new(1.0, theme::OVERLAY_OUTLINE));
                }
            }
        }
        painter.circle_filled(p, radius, if selected.contains(&a.id) { color } else { theme::OVERLAY_TEXT });
        painter.circle_stroke(p, radius, Stroke::new(1.0, Color32::BLACK));
    }
}

pub fn keyboard(state: &mut UiState, ctx: &egui::Context, now: f64) {
    // Not behind a modal window: Enter / Escape belong to it, and Backspace deleted the path
    // layer behind the unsaved-changes prompt.
    if state.tool != Tool::Pen || ctx.egui_wants_keyboard_input() || state.modal_open() { return; }
    // The Paths panel row under the pointer takes Delete / Ctrl+C / Ctrl+V first.
    crate::paths_panel::keys(state, ctx, now);
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        if state.pen.is_editing() || state.pen.is_pending() { state.pen.undo_pending(&state.session); }
        else { state.pen.finish_path(); }
    }
    if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
        if let Err(e) = state.pen.release(&state.session) { state.set_status(e.to_string(), now); }
        state.pen.finish_path();
    }
    // Ctrl+A selects every point of the path (before the layer shortcut takes it).
    if state.pen.preview(&state.session).is_some_and(|p| !p.anchors.is_empty()) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A)) {
        state.pen.select_all(&state.session);
    }
    // Only while the selected point is in the path on screen: the selection outlives its path
    // (another layer selected, the point undone), and Delete then did nothing at all instead of
    // reaching the layer shortcut.
    let selected = state.pen.selected_anchor().is_some_and(|id| state.pen.preview(&state.session).is_some_and(|p| p.anchors.iter().any(|a| a.id == id)));
    if selected && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
        && let Err(e) = state.pen.delete_anchor(&state.session) { state.set_status(e.to_string(), now); }
    // Backspace deletes the whole path (Painter 11): its layer, when the selected layer is one.
    let path_layer = state.session.selected_layer().filter(|l| matches!(&l.content, subcraft_doc::LayerContent::Paint(p) if p.path.is_some())).map(|l| l.id);
    if let Some(layer) = path_layer && !state.pen.is_editing() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)) {
        state.pen.cancel();
        match state.session.execute(subcraft_app::Command::DeleteLayer(layer)) {
            Ok(()) => state.set_status("Path deleted", now),
            Err(e) => state.set_status(e.to_string(), now),
        }
    }
}

pub fn finish_frame(state: &mut UiState, ctx: &egui::Context, now: f64) {
    if ctx.input(|i| i.pointer.primary_released()) && let Err(e) = state.pen.release(&state.session) { state.set_status(e.to_string(), now); }
    if state.pen.is_pending() {
        match state.pen.poll(&mut state.session, 16384) {
            Ok(true) => { state.set_status(format!("Drawing pen path… {:.0}%", state.pen.progress() * 100.0), now); ctx.request_repaint(); }
            Ok(false) => { state.set_status("Pen path updated", now); ctx.request_repaint(); }
            Err(e) => state.set_status(format!("Pen: {e}"), now),
        }
    }
}

pub fn uv_input(state: &mut UiState, ui: &Ui, response: &egui::Response, image: crate::panels::uv_view::Frame) {
    if state.tool != Tool::Pen || ui.ctx().egui_wants_keyboard_input() { return; }
    let (pointer, pressed, down, alt, separate) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.modifiers.alt, i.modifiers.shift));
    let Some(pointer) = pointer else { return; };
    let map = |uv: Vec2| Some(image.to_px(uv));
    // Alt+click on a point deletes it (issue #797); Alt+drag still pans.
    let alt_press = egui::Id::new("pen_uv_alt_press");
    if alt && pressed && response.hovered() {
        let anchor = state.pen.preview(&state.session).and_then(|p| hit(p, None, pointer, map)).filter(|h| h.handle == Handle::Anchor).map(|h| h.anchor);
        ui.data_mut(|d| match anchor {
            Some(a) => { d.insert_temp(alt_press, (a, pointer)); }
            None => { d.remove::<(subcraft_core::AnchorId, egui::Pos2)>(alt_press); }
        });
    } else if !down && let Some((a, start)) = ui.data(|d| d.get_temp::<(subcraft_core::AnchorId, egui::Pos2)>(alt_press)) {
        ui.data_mut(|d| d.remove::<(subcraft_core::AnchorId, egui::Pos2)>(alt_press));
        if alt && start.distance(pointer) < 4.0 && let Err(e) = state.pen.delete_point(&state.session, a) {
            state.set_status(format!("Pen: {e}"), ui.input(|i| i.time));
        }
    }
    if alt { return; }
    let uv = image.to_uv(pointer);
    if pressed && response.hovered() {
        let target = state.pen.preview(&state.session).and_then(|p| hit(p, state.pen.selected_anchor(), pointer, map));
        crate::pen::refresh_style(state);
        if (target.is_some() || image.contains(pointer)) && let Err(e) = state.pen.begin(&state.session, uv, target) { state.set_status(format!("Pen: {e}"), ui.input(|i| i.time)); }
    } else if down && state.pen.is_editing() { state.pen.drag_to(uv, separate); }
}

/// Ribbon path: its image (the current brush tip), Stretching & Tiling mode, copies or aspect
/// factor, mirror every second copy, flip across the path, and whether Base Color takes the
/// image's colour.
fn ribbon_rows(state: &mut UiState, ui: &mut Ui, path: &mut PenPath) -> bool {
    use subcraft_doc::{PathRibbon, RibbonAlign, RibbonMode, RibbonRatio, RibbonTiling};
    let mut changed = false;
    let ribbon = path.ribbon.get_or_insert_with(PathRibbon::default);
    let d = PathRibbon::default();
    let name = ribbon.image.and_then(|id| state.session.resources().get(id)).map_or("none (solid strip)".to_string(), |r| r.name.clone());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(format!("Image: {name}")).color(crate::theme::TEXT_DIM()));
        if ui.small_button("Use current brush tip").on_hover_text("Lay the tip chosen in the Brush settings / Shelf along the path").clicked() {
            ribbon.image = state.session.brush_tip_resource();
            changed = true;
        }
        if ribbon.image.is_some() && ui.small_button("Clear").clicked() {
            ribbon.image = None;
            changed = true;
        }
    });
    let r = ui.checkbox(&mut ribbon.surface, "Lay on the model's surface")
        .on_hover_text("The copies lie on the 3D surface, one after the other at the image's own length: they keep their size and go on over UV seams. The mode, tiling and mirror settings do not apply");
    changed |= reset_on(ui, r, &mut ribbon.surface, d.surface).changed();
    if !ribbon.surface {
    changed |= prop_row_reset(ui, "Mode", &mut ribbon.mode, d.mode, |ui, v| {
        combo(ui, "ribbon_mode", v, &RibbonMode::ALL, |m| m.label())
    }).changed();
    changed |= prop_row_reset(ui, "Tiling mode", &mut ribbon.tiling, d.tiling, |ui, v| {
        combo(ui, "ribbon_tiling", v, &RibbonTiling::ALL, |t| t.label())
            .on_hover_text("None: one copy. Auto: whole copies close to the image's aspect (Stretch), or copies to the end (Keep aspect ratio). Custom: the Copies value")
    }).changed();
    if ribbon.mode == RibbonMode::Stretch {
        // The number of copies only applies to Custom tiling.
        ui.add_enabled_ui(ribbon.tiling == RibbonTiling::Custom, |ui| {
            changed |= slider_row_reset(ui, "Copies", &mut ribbon.tiles, d.tiles, |v| egui::Slider::new(v, PathRibbon::TILES).logarithmic(true)).changed();
        });
        // Painter's end caps: the image's ends keep their length, only its middle stretches.
        let r = ui.checkbox(&mut ribbon.stretch_between_offsets, "Stretch between offsets only")
            .on_hover_text("The parts of the image before the start offset and after the end offset keep their length at the path's width; only the part between them stretches");
        changed |= reset_on(ui, r, &mut ribbon.stretch_between_offsets, d.stretch_between_offsets).changed();
        ui.add_enabled_ui(ribbon.stretch_between_offsets, |ui| {
            changed |= slider_row_reset(ui, "Start offset", &mut ribbon.start_offset, d.start_offset, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
            changed |= slider_row_reset(ui, "End offset", &mut ribbon.end_offset, d.end_offset, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
        });
    } else {
        changed |= slider_row_reset(ui, "Aspect factor", &mut ribbon.tiles, d.tiles, |v| egui::Slider::new(v, PathRibbon::TILES).logarithmic(true)).changed();
        changed |= prop_row_reset(ui, "Ratio", &mut ribbon.ratio, d.ratio, |ui, v| combo(ui, "ribbon_ratio", v, &RibbonRatio::ALL, |r| r.label())).changed();
        changed |= prop_row_reset(ui, "Alignment", &mut ribbon.alignment, d.alignment, |ui, v| combo(ui, "ribbon_alignment", v, &RibbonAlign::ALL, |a| a.label())).changed();
        // Fit to path length only makes whole copies: nothing is cut.
        let r = ui.add_enabled(ribbon.ratio == RibbonRatio::FitWidth, egui::Checkbox::new(&mut ribbon.remove_clipped, "Remove clipped tiles"))
            .on_hover_text("Draw only whole copies of the image, not the cut ones at the ends");
        changed |= reset_on(ui, r, &mut ribbon.remove_clipped, d.remove_clipped).changed();
    }
    }
    ui.horizontal(|ui| {
        let r = ui.checkbox(&mut ribbon.mirror, "Mirror every 2nd copy");
        changed |= reset_on(ui, r, &mut ribbon.mirror, d.mirror).changed();
        let r = ui.checkbox(&mut ribbon.flip, "Flip image");
        changed |= reset_on(ui, r, &mut ribbon.flip, d.flip).changed();
    });
    let r = ui.checkbox(&mut ribbon.color_from_image, "Base Color from the image").on_hover_text("Otherwise the image only shapes the strip and Base Color is the value below");
    changed |= reset_on(ui, r, &mut ribbon.color_from_image, d.color_from_image).changed();
    changed
}

/// A dropdown of `options`; its response is marked changed when a new option was picked.
fn combo<T: PartialEq + Copy>(ui: &mut Ui, id: &str, value: &mut T, options: &[T], label: impl Fn(T) -> &'static str) -> egui::Response {
    let mut picked = false;
    let mut r = egui::ComboBox::from_id_salt(id).selected_text(label(*value)).show_ui(ui, |ui| {
        for &o in options {
            picked |= ui.selectable_value(value, o, label(o)).changed();
        }
    }).response;
    if picked {
        r.mark_changed();
    }
    r
}

/// The stitch a path is drawn with (by its stamped tip), for the stitch row's selection.
fn stitch_of(state: &UiState, path: &PenPath) -> Option<&'static subcraft_app::stitch::Stitch> {
    let tip = path.stamp.and_then(|s| s.alpha).and_then(|id| state.session.resources().get(id)).map(|r| r.name.clone());
    subcraft_app::stitch::of_path(path, tip.as_deref())
}

/// Before a click that may start a new path: the chosen stitch's tip has to be a resource of
/// the project that is open now (the choice outlives New Project / Open).
pub fn refresh_style(state: &mut UiState) {
    // A tile's images belong to the project it was chosen in.
    if let Some(tile) = state.pen.tile && [tile.image, tile.height, tile.normal].into_iter().flatten().any(|id| state.session.resources().get(id).is_none()) {
        state.pen.tile = None;
    }
    if let Some(style) = state.pen.style && style.tip.is_none_or(|id| state.session.resources().get(id).is_none()) {
        state.pen.style = Some(subcraft_app::stitch::style(&mut state.session, style.stitch, &state.library.alphas));
    }
}

/// The sample stitch tiles, made once.
fn sample_tiles() -> &'static [subcraft_app::assets::stitch_tiles::StitchTile] {
    static TILES: std::sync::OnceLock<Vec<subcraft_app::assets::stitch_tiles::StitchTile>> = std::sync::OnceLock::new();
    TILES.get_or_init(subcraft_app::assets::stitch_tiles::builtin)
}

/// The pen draws a stitch tile (colour, height and normal images laid along the path): new
/// paths take it, and so does the selected path with `restyle_selected`.
pub fn choose_tile(state: &mut UiState, tile: subcraft_app::stitch::TileStyle, name: &str, restyle_selected: bool, now: f64) {
    state.pen.tile = Some(tile);
    let selected = state.pen.preview(&state.session).cloned().filter(|_| restyle_selected);
    let Some(mut path) = selected else {
        state.set_status(format!("{name}: click on the model to place the points of the path, Enter finishes it"), now);
        return;
    };
    let channels = state.session.channels();
    tile.apply_to_path(&mut path, |k| channels.contains(&k));
    match state.pen.restyle_path(&state.session, path, "Stitch tile").and_then(|()| state.pen.release(&state.session)) {
        Ok(()) => state.set_status(format!("{name} on this path and on new paths"), now),
        Err(e) => state.set_status(e.to_string(), now),
    }
}

/// Import the stitch tile the image at `file` belongs to (the colour, height and normal images
/// with the same name beside it) and draw with it.
pub fn import_tile(state: &mut UiState, file: &std::path::Path, restyle_selected: bool, now: f64) {
    match state.session.import_stitch_tile(file) {
        Ok((name, tile)) => {
            let parts = [("colour", tile.image.is_some()), ("height", tile.height.is_some()), ("normal", tile.normal.is_some())];
            let found: Vec<&str> = parts.iter().filter(|p| p.1).map(|p| p.0).collect();
            choose_tile(state, tile, &format!("Tile {name} ({})", found.join(", ")), restyle_selected, now);
        }
        Err(e) => state.set_status(format!("Stitch tile: {e}"), now),
    }
}

/// The tile row under the stitch tiles: the sample tiles and Import. True when one was chosen.
fn tile_row(state: &mut UiState, ui: &mut Ui, restyle_selected: bool, now: f64) -> bool {
    let mut picked = None;
    let mut import = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Tiles").color(theme::TEXT_DIM())).on_hover_text("A stitch made of images: colour, height and normal laid along the path");
        for (i, tile) in sample_tiles().iter().enumerate() {
            if ui.small_button(tile.name.trim_start_matches("Tile: ")).on_hover_text(tile.description).clicked() {
                picked = Some(i);
            }
        }
        import = ui.small_button("Import...").on_hover_text("Use your own images as a stitch: pick the colour, height or normal image of one repeat of the seam. The others are found by name beside it (seam_color.png, seam_height.png, seam_normal.png). The seam runs along the image from left to right").clicked();
    });
    if let Some(i) = picked {
        let tile = &sample_tiles()[i];
        let style = subcraft_app::stitch::sample_tile(&mut state.session, tile);
        choose_tile(state, style, tile.name, restyle_selected, now);
        return true;
    }
    if import && let Some(file) = rfd::FileDialog::new().add_filter("Images", &["png", "jpg", "jpeg", "tga", "tif", "tiff", "bmp", "exr", "webp"]).pick_file() {
        import_tile(state, &file, restyle_selected, now);
        return true;
    }
    false
}

/// Choose what the pen draws: a stitch, or a plain line (`None`). New paths take it, and so does
/// the path the next click would add to (the selected path, unless it was finished with Enter).
pub fn choose_stitch(state: &mut UiState, stitch: Option<&'static subcraft_app::stitch::Stitch>, restyle_selected: bool, now: f64) {
    state.pen.tile = None;
    state.pen.style = stitch.map(|s| subcraft_app::stitch::style(&mut state.session, s, &state.library.alphas));
    let selected = state.pen.preview(&state.session).cloned().filter(|_| restyle_selected);
    let Some(mut path) = selected else {
        state.set_status(match stitch {
            Some(s) => format!("{}: click on the model to place the points of the stitched path, Enter finishes it", s.name),
            None => "Plain line: new paths are a stroke of the brush".to_string(),
        }, now);
        return;
    };
    match state.pen.style {
        Some(style) => {
            let channels = state.session.channels();
            style.stitch.apply_to_path(&mut path, style.tip, |k| channels.contains(&k));
        }
        None => path.stamp = None,
    }
    let name = stitch.map_or("Pen path", |s| s.name);
    let done = state.pen.restyle_path(&state.session, path, name).and_then(|()| state.pen.release(&state.session));
    match (done, stitch) {
        (Err(e), _) => state.set_status(e.to_string(), now),
        (Ok(()), Some(s)) => state.set_status(format!("{} on this path and on new paths", s.name), now),
        (Ok(()), None) => state.set_status("Plain line on this path and on new paths", now),
    }
}

/// A small drawing of a stitch (or of the plain line) for its tile.
fn stitch_icon(painter: &egui::Painter, rect: egui::Rect, stitch: Option<&subcraft_app::stitch::Stitch>, color: Color32) {
    let stroke = Stroke::new(2.0, color);
    let (l, r, y) = (rect.left() + 5.0, rect.right() - 5.0, rect.center().y);
    let n = 3;
    let cell = (r - l) / n as f32;
    let Some(s) = stitch else {
        painter.line_segment([Pos2::new(l, y), Pos2::new(r, y)], stroke);
        return;
    };
    for i in 0..n {
        let (a, b) = (l + cell * i as f32, l + cell * (i + 1) as f32);
        let mid = (a + b) * 0.5;
        match s.tip {
            "Stitch Cross" => {
                let h = cell * 0.32;
                painter.line_segment([Pos2::new(mid - h, y - h), Pos2::new(mid + h, y + h)], stroke);
                painter.line_segment([Pos2::new(mid - h, y + h), Pos2::new(mid + h, y - h)], stroke);
            }
            "Stitch Zigzag" => {
                let h = cell * 0.3;
                painter.line_segment([Pos2::new(a, y - h), Pos2::new(mid, y + h)], stroke);
                painter.line_segment([Pos2::new(mid, y + h), Pos2::new(b, y - h)], stroke);
            }
            "Stitch Saddle" => {
                painter.line_segment([Pos2::new(a + 1.5, y + 3.0), Pos2::new(b - 1.5, y - 3.0)], Stroke::new(3.0, color));
            }
            "Stitch Double" => {
                for off in [-4.0, 4.0] {
                    painter.line_segment([Pos2::new(a + 2.0, y + off), Pos2::new(b - 2.0, y + off)], stroke);
                }
            }
            "Stitch Whip" => {
                for k in 0..2 {
                    let x = a + cell * (0.25 + 0.5 * k as f32);
                    painter.line_segment([Pos2::new(x - 2.0, y + 6.0), Pos2::new(x + 2.0, y - 6.0)], stroke);
                }
            }
            "Stitch Blanket" => {
                painter.line_segment([Pos2::new(a, y + 5.0), Pos2::new(b, y + 5.0)], stroke);
                painter.line_segment([Pos2::new(mid, y + 5.0), Pos2::new(mid, y - 6.0)], stroke);
            }
            "Stitch Chain" => {
                painter.add(egui::Shape::ellipse_stroke(Pos2::new(mid, y), egui::vec2(cell * 0.5, 3.5), Stroke::new(1.5, color)));
            }
            "Stitch Herringbone" => {
                painter.line_segment([Pos2::new(a - 1.0, y + 6.0), Pos2::new(mid + 1.5, y - 6.0)], Stroke::new(1.5, color));
                painter.line_segment([Pos2::new(mid - 1.5, y - 6.0), Pos2::new(b + 1.0, y + 6.0)], Stroke::new(1.5, color));
            }
            "Stitch Baseball" => {
                painter.line_segment([Pos2::new(a + 1.0, y - 7.0), Pos2::new(b - 2.0, y - 1.0)], stroke);
                painter.line_segment([Pos2::new(a + 1.0, y + 7.0), Pos2::new(b - 2.0, y + 1.0)], stroke);
            }
            "Stitch Triple" => {
                for off in [-6.0, 0.0, 6.0] {
                    painter.line_segment([Pos2::new(a + 2.0, y + off), Pos2::new(b - 2.0, y + off)], Stroke::new(1.5, color));
                }
            }
            "Stitch Cord" => {
                painter.line_segment([Pos2::new(a, y), Pos2::new(b, y)], Stroke::new(5.0, color.gamma_multiply(0.45)));
                painter.line_segment([Pos2::new(mid - 2.0, y + 2.5), Pos2::new(mid + 2.0, y - 2.5)], Stroke::new(1.5, color));
            }
            "Stitch Needle Holes" => {
                painter.circle_filled(Pos2::new(mid, y), 2.2, color);
            }
            _ => {
                // Straight; Staggered puts every second stitch on the other side of the line.
                let off = if s.alternate != 0.0 { if i % 2 == 0 { -3.0 } else { 3.0 } } else { 0.0 };
                painter.line_segment([Pos2::new(a + 2.0, y + off), Pos2::new(b - 2.0, y + off)], stroke);
            }
        }
    }
}

/// The stitch row: a tile for the plain line and one per stitch, the current one outlined.
/// Returns the tile that was clicked.
fn stitch_row(ui: &mut Ui, current: Option<&'static subcraft_app::stitch::Stitch>) -> Option<Option<&'static subcraft_app::stitch::Stitch>> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        let options = std::iter::once(None).chain(subcraft_app::stitch::STITCHES.iter().map(Some));
        for option in options {
            let selected = option.map(|s| s.name) == current.map(|s| s.name);
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(44.0, 30.0), egui::Sense::click());
            let (name, about) = option.map_or(("Plain line", "A continuous stroke of the brush along the path"), |s| (s.name, s.description));
            let resp = resp.on_hover_text(format!("{name}\n{about}"));
            let bg = if selected { theme::BG_3() } else if resp.hovered() { theme::BG_2() } else { theme::BG_1() };
            ui.painter().rect_filled(rect, egui::CornerRadius::same(theme::radius()), bg);
            let outline = if selected { Stroke::new(1.5, theme::ACCENT()) } else { Stroke::new(1.0, theme::TEXT_FAINT().gamma_multiply(0.5)) };
            ui.painter().rect_stroke(rect, egui::CornerRadius::same(theme::radius()), outline, egui::StrokeKind::Inside);
            stitch_icon(ui.painter(), rect, option, if selected { theme::ACCENT() } else { theme::TEXT() });
            if resp.clicked() {
                picked = Some(option);
            }
        }
    });
    picked
}

/// A stitch needs the Height channel to be raised: say so when the texture set has none, with
/// a button that adds it.
fn height_note(state: &mut UiState, ui: &mut Ui, now: f64) {
    if state.session.channels().contains(&subcraft_core::ChannelKind::Height) {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("This texture set has no Height channel, so stitches are flat colour.").small().color(theme::WARNING()));
        if ui.small_button("Add Height").on_hover_text("Add the Height channel to this texture set, so stitches are raised").clicked() {
            let texture_set = state.session.selected_texture_set().id;
            match state.session.execute(subcraft_app::Command::AddChannel { texture_set, kind: subcraft_core::ChannelKind::Height }) {
                Ok(()) => state.set_status("Height channel added: choose the stitch again to raise this path", now),
                Err(e) => state.set_status(e.to_string(), now),
            }
        }
    });
}

/// Properties of the Pen tool before a path exists (the selected layer is not a path): what
/// the next path is drawn with.
pub fn tool_section(state: &mut UiState, ui: &mut Ui, now: f64) {
    ui.label(egui::RichText::new("Draw with").color(theme::TEXT_DIM()));
    let current = state.pen.style.map(|s| s.stitch);
    if let Some(choice) = stitch_row(ui, current) {
        choose_stitch(state, choice, false, now);
    }
    tile_row(state, ui, false, now);
    let name = if state.pen.tile.is_some() { "Stitch tile" } else { state.pen.style.map_or("Plain line", |s| s.stitch.name) };
    ui.label(egui::RichText::new(name).strong());
    if state.pen.style.is_some() || state.pen.tile.is_some() {
        height_note(state, ui, now);
    }
    crate::widgets::hint(ui, "Choose a stitch, then click on the model to place the points of the path (drag for a curve). Enter finishes the path. Width, spacing, thread colour and height can be changed afterwards, here.");
    auto_stitcher(state, ui, true, now);
}

/// Painter's Auto Stitcher: the chosen stitch placed along the UV seams, the open borders or
/// the edge of the selected layer's mask, without drawing.
fn auto_stitcher(state: &mut UiState, ui: &mut Ui, open: bool, now: f64) {
    use subcraft_app::auto_stitch::{AutoStitch, StitchAlong};
    ui.add_space(6.0);
    egui::CollapsingHeader::new("Auto Stitcher").id_salt(("pen_auto_stitcher", open)).default_open(open).show(ui, |ui| {
        let d = AutoStitch::default();
        prop_row_reset(ui, "Along", &mut state.auto_stitch.along, d.along, |ui, v| combo(ui, "auto_stitch_along", v, &StitchAlong::ALL, |a| a.label()))
            .on_hover_text("UV seams: where two UV islands meet on the model. Open borders: the free edges of the mesh, like a hem. Mask edge: the outline of the selected layer's mask");
        slider_row_reset(ui, "Distance (stitch widths)", &mut state.auto_stitch.inset, d.inset, |v| egui::Slider::new(v, AutoStitch::INSET))
            .on_hover_text("How far from the edge the row runs, in stitch widths. At 0 a UV seam gets one row right on it; above 0 it gets a row on each side");
        let r = ui.checkbox(&mut state.auto_stitch.smooth, "Smooth curves").on_hover_text("Round the rows into curves through their points. Sharp corners stay corners. Off: straight segments");
        reset_on(ui, r, &mut state.auto_stitch.smooth, d.smooth);
        if ui.button("Place stitches").on_hover_text("Add the stitch chosen above along every seam, border or mask edge of this texture set. Each row is its own path layer, in one folder: edit, restyle or delete any of them afterwards. One undo step").clicked() {
            place_auto_stitches(state, now);
        }
    });
}

/// Run the Auto Stitcher with the panel's settings and say what it did.
pub fn place_auto_stitches(state: &mut UiState, now: f64) {
    refresh_style(state);
    match state.pen.auto_stitch(&mut state.session, state.auto_stitch) {
        Ok(made) => {
            state.gpu_dirty = true;
            let rows = if made.paths == 1 { "1 row of stitches".to_string() } else { format!("{} rows of stitches", made.paths) };
            let left = if made.skipped > 0 { format!(" The {} shortest lines were left out", made.skipped) } else { String::new() };
            state.set_status(format!("Auto Stitcher: {rows} added, each as its own path layer.{left}"), now);
        }
        Err(e) => state.set_status(format!("Auto Stitcher: {e}"), now),
    }
}

/// The few settings of a stitch, in its own words: size, spacing, thread colour and how far it
/// is raised. They edit the path's width, stamp spacing and channel values.
fn stitch_rows(state: &mut UiState, ui: &mut Ui, path: &mut PenPath, stitch: &'static subcraft_app::stitch::Stitch, now: f64) -> bool {
    use subcraft_core::ChannelKind;
    let mut changed = false;
    let mut size = path.radius * 200.0;
    changed |= slider_row_reset(ui, "Stitch size", &mut size, stitch.radius() * 200.0, |v| egui::Slider::new(v, 0.05..=20.0).logarithmic(true).suffix("%"))
        .on_hover_text("Width of the stitch line, in percent of the texture")
        .changed();
    path.radius = (size / 200.0).clamp(0.00001, 0.5);
    if let Some(stamp) = path.stamp.as_mut() {
        let mut spacing = stamp.spacing * 100.0;
        changed |= slider_row_reset(ui, "Spacing", &mut spacing, stitch.spacing * 100.0, |v| egui::Slider::new(v, 20.0..=400.0).logarithmic(true).suffix("%"))
            .on_hover_text("Distance from one stitch to the next, in percent of the stitch size: 100% joins them end to end")
            .changed();
        stamp.spacing = (spacing / 100.0).clamp(*subcraft_doc::PathStamp::SPACING.start(), *subcraft_doc::PathStamp::SPACING.end());
    }
    if let Some(value) = path.values.get_mut(&ChannelKind::BaseColor) {
        crate::widgets::prop_row(ui, "Thread colour", |ui| { changed |= crate::widgets::channel_value(ui, ChannelKind::BaseColor, value).changed; });
    }
    if let Some(value) = path.values.get_mut(&ChannelKind::Height) {
        changed |= slider_row_reset(ui, "Raised", &mut value.0[0], stitch.height, |v| egui::Slider::new(v, -1.0..=1.0))
            .on_hover_text("Height of the thread: above 0 it stands out of the surface, below 0 it is pressed in")
            .changed();
    }
    // Needle holes between the stitches, as a second path on the same points.
    if subcraft_app::stitch::takes_holes(stitch) && path.anchors.len() > 1
        && ui.button("Add needle holes").on_hover_text("Add a second path on the same points that presses a needle hole in between every two stitches. It is its own layer: move or delete it on its own").clicked()
    {
        let holes = subcraft_app::stitch::find("Stitch: Seam Holes").map(|h| subcraft_app::stitch::style(&mut state.session, h, &state.library.alphas));
        let channels = state.session.channels();
        let result = match holes {
            Some(style) => state.pen.add_path_layer(&mut state.session, subcraft_app::stitch::holes_path(path, style, |k| channels.contains(&k)), "Stitch: Seam Holes"),
            None => Err(subcraft_app::CommandError::Invalid("the needle hole stitch is missing".into())),
        };
        match result {
            Ok(()) => state.set_status("Needle holes added as their own path layer, under this one in the list", now),
            Err(e) => state.set_status(format!("Needle holes: {e}"), now),
        }
    }
    // A pressed seam under the stitches: a soft line of negative Height on the same points.
    if stitch.height > 0.0 && path.anchors.len() > 1
        && ui.button("Add seam groove").on_hover_text("Add a second path on the same points that presses a soft line into the surface, so the stitches sit in a seam. Height only. It is its own layer: move or delete it on its own").clicked()
    {
        let channels = state.session.channels();
        let result = match subcraft_app::stitch::groove_path(path, |k| channels.contains(&k)) {
            Some(groove) => state.pen.add_path_layer(&mut state.session, groove, "Seam groove"),
            None => Err(subcraft_app::CommandError::Invalid("this texture set has no Height channel".into())),
        };
        match result {
            Ok(()) => state.set_status("Seam groove added as its own path layer", now),
            Err(e) => state.set_status(format!("Seam groove: {e}"), now),
        }
    }
    changed
}

/// The Stitches button of the tool rail: the Pen tool with a stitch chosen (Straight unless one
/// was chosen before), ready for the first click on the model.
pub fn start_stitching(state: &mut UiState, now: f64) {
    state.tool = crate::state::Tool::Pen;
    state.picking_parts = false;
    let stitch = state.pen.style.map(|s| s.stitch).or_else(|| subcraft_app::stitch::find("Stitch: Straight"));
    choose_stitch(state, stitch, false, now);
    state.set_status(STITCH_HINT, now);
}

/// What to do next, said once the stitch tools are opened from the tool rail or the Edit menu.
pub const STITCH_HINT: &str = "Stitches: click points on the model to sew along them, Enter finishes the row. Pick the stitch in Properties, or let the Auto Stitcher there place the rows for you";

/// Where the stitch guide is read (Help > Stitches guide, Edit > Stitches > How to...).
pub const STITCH_GUIDE: &str = "https://github.com/Aalzard/subcraft/blob/main/docs/stitches.md";

/// Edit > Stitches: the ways into the stitch tools, by name, for who does not know the tool
/// rail's button.
pub fn stitch_menu(state: &mut UiState, ui: &mut Ui, now: f64) {
    ui.set_min_width(260.0);
    if ui.button("Draw stitches with the pen").on_hover_text("Click points on the model and a row of stitches is sewn along them. The same as the Stitches button in the tool rail").clicked() {
        start_stitching(state, now);
        ui.close();
    }
    if ui.button("Auto Stitcher: place along UV seams").on_hover_text("Rows of the chosen stitch along every UV seam of this texture set, without drawing. More choices (open borders, a mask's edge, distance) are in Properties > Auto Stitcher").clicked() {
        start_stitching(state, now);
        state.auto_stitch.along = subcraft_app::auto_stitch::StitchAlong::Seams;
        place_auto_stitches(state, now);
        ui.close();
    }
    ui.separator();
    if ui.button("How to make stitches (guide)").on_hover_text(STITCH_GUIDE).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(STITCH_GUIDE));
        ui.close();
    }
}

/// The tool rail's Stitches button: three stitches drawn on a tool button.
pub fn stitch_tool_button(ui: &mut Ui, selected: bool, tooltip: &str) -> egui::Response {
    let resp = crate::widgets::tool_button(ui, "", selected, tooltip);
    let color = if selected { theme::ACCENT() } else if resp.hovered() { theme::TEXT() } else { theme::TEXT_DIM() };
    let c = resp.rect.center();
    // Three stitches in a row with clear gaps, and the needle holes at their ends: the dashes
    // on one slanted line read as a plain line at this size.
    for i in -1..=1 {
        let at = c + egui::vec2(i as f32 * 8.0, 0.0);
        ui.painter().line_segment([at + egui::vec2(-2.6, 0.0), at + egui::vec2(2.6, 0.0)], Stroke::new(2.6, color));
    }
    for i in [-1.5f32, -0.5, 0.5, 1.5] {
        ui.painter().circle_filled(c + egui::vec2(i * 8.0, 0.0), 0.9, color.gamma_multiply(0.7));
    }
    resp
}

/// Every setting of a path: type, width, stamping, opacity and the channels it paints.
fn path_rows(state: &mut UiState, ui: &mut Ui, path: &mut PenPath) -> bool {
    let mut changed = false;
    // Painter's path types: a stroke along the curve, or its filled interior.
    changed |= prop_row_reset(ui, "Path type", &mut path.kind, subcraft_doc::PathKind::default(), |ui, v| {
        combo(ui, "pen_path_kind", v, &subcraft_doc::PathKind::ALL, |k| k.label())
    }).changed();
    let filled = path.kind == subcraft_doc::PathKind::Filled;
    if path.kind == subcraft_doc::PathKind::Ribbon {
        changed |= ui.add_enabled(path.anchors.len() > 1, egui::Checkbox::new(&mut path.closed, "Closed path")).changed();
        let mut width = path.radius * 200.0;
        changed |= crate::widgets::slider_row(ui, "Width (% UV)", egui::Slider::new(&mut width, 0.01..=100.0).logarithmic(true)).changed();
        path.radius = width / 200.0;
        changed |= ribbon_rows(state, ui, path);
    } else if filled {
        ui.label(egui::RichText::new("The interior is filled; the path closes on its first point").small().color(crate::theme::TEXT_DIM()));
    } else {
        changed |= ui.add_enabled(path.anchors.len() > 1, egui::Checkbox::new(&mut path.closed, "Closed path")).changed();
        let mut width = path.radius * 200.0;
        changed |= crate::widgets::slider_row(ui, "Width (% UV)", egui::Slider::new(&mut width, 0.01..=100.0).logarithmic(true)).changed();
        path.radius = width / 200.0;
        changed |= crate::widgets::slider_row(ui, "Hardness", egui::Slider::new(&mut path.hardness, 0.0..=1.0)).changed();
        // Brush tip stamped along the path, with spacing (Painter's brush on a path).
        let mut stamped = path.stamp.is_some();
        if ui.checkbox(&mut stamped, "Stamp the brush tip").on_hover_text("Place the current brush tip along the path instead of one continuous stroke").changed() {
            changed = true;
            path.stamp = stamped.then(|| subcraft_doc::PathStamp { alpha: state.session.brush_tip_resource(), ..Default::default() });
        }
        if let Some(stamp) = path.stamp.as_mut() {
            let ds = subcraft_doc::PathStamp::default();
            let mut spacing = stamp.spacing * 100.0;
            changed |= slider_row_reset(ui, "Spacing (%)", &mut spacing, ds.spacing * 100.0, |v| egui::Slider::new(v, 2.0..=400.0).logarithmic(true)).changed();
            stamp.spacing = (spacing / 100.0).clamp(*subcraft_doc::PathStamp::SPACING.start(), *subcraft_doc::PathStamp::SPACING.end());
            let r = ui.checkbox(&mut stamp.follow, "Follow path").on_hover_text("Turn each stamp along the curve");
            changed |= reset_on(ui, r, &mut stamp.follow, ds.follow).changed();
            let r = ui.checkbox(&mut stamp.surface, "On the surface").on_hover_text("Lay the stamps on the model instead of in UV space: they keep their size where the UV scale changes and continue over UV seams. Between two points on different UV islands the path runs straight over the surface");
            changed |= reset_on(ui, r, &mut stamp.surface, ds.surface).changed();
            changed |= slider_row_reset(ui, "Alternate offset", &mut stamp.alternate, ds.alternate, |v| egui::Slider::new(v, subcraft_doc::PathStamp::ALTERNATE))
                .on_hover_text("Every second stamp moves across the path by this fraction of half the width")
                .changed();
            let tip = stamp.alpha.and_then(|id| state.session.resources().get(id)).map_or("Round".to_string(), |r| r.name.clone());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("Tip: {tip}")).color(crate::theme::TEXT_DIM()));
                if ui.small_button("Use current brush tip").on_hover_text("Stamp the tip chosen in the Brush settings / Shelf").clicked() {
                    stamp.alpha = state.session.brush_tip_resource();
                    changed = true;
                }
            });
        }
    }
    changed |= crate::widgets::slider_row(ui, "Opacity", egui::Slider::new(&mut path.opacity, 0.0..=1.0)).changed();
    for kind in state.session.channels() {
        let mut enabled = path.values.contains_key(&kind);
        let editable = !enabled || path.values.len() > 1;
        let r = ui.add_enabled(editable, egui::Checkbox::new(&mut enabled, kind.display_name())).on_hover_text("Choose the channels this path paints. Hide the layer to hide all channels.");
        if r.changed() {
            changed = true;
            if enabled { path.values.insert(kind, kind.default_paint_value()); }
            else { path.values.remove(&kind); }
        }
        if let Some(value) = path.values.get_mut(&kind) {
            crate::widgets::prop_row(ui, "Value", |ui| { changed |= crate::widgets::channel_value(ui, kind, value).changed; });
        }
    }
    changed
}

pub fn properties(state: &mut UiState, ui: &mut Ui, path: &PenPath, now: f64) {
    // What the path is drawn with: a plain line or a stitch.
    let current = stitch_of(state, path);
    if let Some(choice) = stitch_row(ui, current) {
        choose_stitch(state, choice, true, now);
        return;
    }
    if tile_row(state, ui, true, now) {
        return;
    }
    let tiled = subcraft_app::stitch::tile_of_path(path).is_some();
    ui.label(egui::RichText::new(if tiled { "Stitch tile" } else { current.map_or(if path.stamp.is_some() { "Stamped tip" } else { "Plain line" }, |s| s.name) }).strong());
    if current.is_some() && !path.values.contains_key(&subcraft_core::ChannelKind::Height) {
        height_note(state, ui, now);
    }
    let mut path = path.clone(); let mut changed = false;
    if let Some(stitch) = current {
        changed |= stitch_rows(state, ui, &mut path, stitch, now);
    }
    if tiled {
        let mut size = path.radius * 200.0;
        changed |= slider_row_reset(ui, "Stitch size", &mut size, 3.0, |v| egui::Slider::new(v, 0.05..=20.0).logarithmic(true).suffix("%")).on_hover_text("Width of the tile, in percent of the texture").changed();
        path.radius = (size / 200.0).clamp(0.00001, 0.5);
        if let Some(value) = path.values.get_mut(&subcraft_core::ChannelKind::Height) {
            changed |= slider_row_reset(ui, "Raised", &mut value.0[0], 0.6, |v| egui::Slider::new(v, -1.0..=1.0)).on_hover_text("How far the tile's height map stands out of the surface").changed();
        }
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("New path").clicked() { state.pen.new_path(&state.session); state.tool = Tool::Pen; }
        let selected = state.pen.selected_anchor().is_some();
        for (label, smooth) in [("Corner", false), ("Smooth", true)] {
            if ui.add_enabled(selected, egui::Button::new(label)).clicked() && let Err(e) = state.pen.shape_point(&state.session, smooth) { state.set_status(e.to_string(), now); }
        }
        if ui.add_enabled(selected, egui::Button::new("Delete point")).clicked() && let Err(e) = state.pen.delete_anchor(&state.session) { state.set_status(e.to_string(), now); }
        if ui.add_enabled(path.anchors.len() > 1, egui::Button::new("Reverse")).on_hover_text("Run the path the other way: stamps and a ribbon's image start from the other end").clicked()
            && let Err(e) = state.pen.reverse_path(&state.session) { state.set_status(e.to_string(), now); }
    });
    // Mirror the path across the model's symmetry plane (issue #796): copy-paste the path first
    // to keep both sides.
    ui.horizontal(|ui| {
        ui.label("Mirror path");
        for (axis, label) in ["X", "Y", "Z"].into_iter().enumerate() {
            if ui.add_enabled(!path.anchors.is_empty(), egui::Button::new(label))
                .on_hover_text(format!("Move every point and tangent of this path to its mirror image across the {label} symmetry plane, on the model in 3D (works with rotated or separate UV islands). Copy and paste the path first to keep the original"))
                .clicked()
            {
                match state.pen.mirror_path(&state.session, axis) {
                    Ok(()) => state.set_status(format!("Path mirrored across {label}"), now),
                    Err(e) => state.set_status(e.to_string(), now),
                }
            }
        }
    });
    // Painter's path display settings.
    egui::CollapsingHeader::new("Display").id_salt("pen_display").default_open(false).show(ui, |ui| {
        let d = &mut state.pen_display;
        let dd = PenDisplay::default();
        let r = ui.checkbox(&mut d.show, "Show paths").on_hover_text("Show the paths and their points in the views");
        reset_on(ui, r, &mut d.show, dd.show);
        slider_row_reset(ui, "Handle size", &mut d.handle_size, dd.handle_size, |v| egui::Slider::new(v, PenDisplay::HANDLE_SIZE));
        slider_row_reset(ui, "Path width", &mut d.path_width, dd.path_width, |v| egui::Slider::new(v, PenDisplay::PATH_WIDTH));
        crate::widgets::prop_row(ui, "Path colour", |ui| {
            let mut c = d.color();
            if crate::color_picker::swatch_color32(ui, &mut c).changed() {
                d.path_color = Some(c);
            }
            if d.path_color.is_some() && ui.small_button("Theme").on_hover_text("Back to the theme's accent colour").clicked() {
                d.path_color = None;
            }
        });
        prop_row_reset(ui, "Other paths", &mut d.unselected_color, dd.unselected_color, |ui, c| {
            crate::color_picker::swatch_color32(ui, c).on_hover_text("Colour of the texture set's other paths")
        });
        ui.horizontal(|ui| {
            let r = ui.checkbox(&mut d.tangents, "Tangents");
            reset_on(ui, r, &mut d.tangents, dd.tangents);
            let r = ui.checkbox(&mut d.normals, "Normals");
            reset_on(ui, r, &mut d.normals, dd.normals);
            let r = ui.checkbox(&mut d.direction, "Direction");
            reset_on(ui, r, &mut d.direction, dd.direction);
        });
    });
    auto_stitcher(state, ui, false, now);
    // Painter's magnet menu: snap new and moved points to the model.
    crate::widgets::prop_row(ui, "Snap", |ui| {
        let s = &mut state.pen_snap;
        let r = ui.toggle_value(&mut s.vertices, "Vertices").on_hover_text("New and moved points jump to the model's vertices near the pointer");
        reset_on(ui, r, &mut s.vertices, false);
        let r = ui.toggle_value(&mut s.edges, "Edges").on_hover_text("New and moved points jump onto the model's edges near the pointer");
        reset_on(ui, r, &mut s.edges, false);
        let r = ui.toggle_value(&mut s.edge_centres, "Edge centres").on_hover_text("New and moved points jump to the centres of the model's edges near the pointer");
        reset_on(ui, r, &mut s.edge_centres, false);
    });
    slider_row_reset(ui, "Snap angle", &mut state.pen_snap.angle_deg, PenSnap::default().angle_deg, |v| egui::Slider::new(v, PenSnap::ANGLE).suffix("\u{00b0}"))
        .on_hover_text("Ctrl while adding a point: the direction from the previous point snaps to steps of this angle");
    if current.is_some() {
        // A stitch shows its few settings above; everything else is one click away.
        egui::CollapsingHeader::new("All path settings").id_salt("pen_all_settings").default_open(false).show(ui, |ui| {
            changed |= path_rows(state, ui, &mut path);
        });
    } else {
        changed |= path_rows(state, ui, &mut path);
    }
    if changed {
        if let Err(e) = state.pen.set_path(&state.session, path) { state.set_status(e.to_string(), now); }
        if !ui.input(|i| i.pointer.primary_down()) && let Err(e) = state.pen.release(&state.session) { state.set_status(e.to_string(), now); }
    }
    crate::widgets::hint(ui, "Click to add a point; drag on creation for Bézier handles. Drag points or handles to edit; Shift breaks the mirrored handle. Enter finishes, Esc cancels an edit, Delete or Alt+click removes a point. Middle/Alt drag pans in 2D.");
}

#[cfg(test)]
mod snap_tests {
    use super::*;

    #[test]
    fn direction_marks_follow_the_line_at_their_spacing() {
        // A straight 200-point line to the right: arrows every 60 from 30, pointing right.
        let line = [Pos2::new(0.0, 0.0), Pos2::new(120.0, 0.0), Pos2::new(200.0, 0.0)];
        let marks = direction_marks(&line, 60.0, 7.0);
        let tips: Vec<f32> = marks.iter().map(|m| m[0].x).collect();
        assert_eq!(tips, vec![30.0, 90.0, 150.0], "spacing carries across segments");
        assert!(marks.iter().all(|[tip, a, b]| a.x < tip.x && b.x < tip.x && (a.y + b.y).abs() < 1e-4), "pointing along the line");
        assert!(direction_marks(&[Pos2::ZERO], 60.0, 7.0).is_empty());
        let d = PenDisplay::default();
        assert!(d.show && d.tangents && !d.normals && !d.direction && d.path_color.is_none());
    }

    #[test]
    fn snapping_prefers_corners_and_centres_then_edges_within_the_radius() {
        let tri = [Pos2::new(0.0, 0.0), Pos2::new(100.0, 0.0), Pos2::new(0.0, 100.0)];
        let all = PenSnap { vertices: true, edges: true, edge_centres: true, ..PenSnap::default() };
        let near = |got: Option<Pos2>, want: Pos2| got.is_some_and(|g| g.distance(want) < 1e-3);
        assert!(near(snap_to_triangle(Pos2::new(4.0, 3.0), tri, all), Pos2::new(0.0, 0.0)), "corner");
        assert!(near(snap_to_triangle(Pos2::new(52.0, 6.0), tri, all), Pos2::new(50.0, 0.0)), "edge centre");
        assert!(near(snap_to_triangle(Pos2::new(30.0, 5.0), tri, all), Pos2::new(30.0, 0.0)), "onto the edge");
        assert_eq!(snap_to_triangle(Pos2::new(30.0, 30.0), tri, all), None, "nothing near");
        // Only what is enabled.
        let edges_only = PenSnap { edges: true, ..Default::default() };
        assert!(near(snap_to_triangle(Pos2::new(4.0, 3.0), tri, edges_only), Pos2::new(4.0, 0.0)));
        assert_eq!(snap_to_triangle(Pos2::new(4.0, 3.0), tri, PenSnap::default()), None);
        assert!(!PenSnap::default().any() && all.any());
        // The angle step: 15 degrees by default, kept in range.
        assert!((PenSnap::default().angle() - 15f32.to_radians()).abs() < 1e-6);
        assert!((PenSnap { angle_deg: 400.0, ..PenSnap::default() }.angle() - 90f32.to_radians()).abs() < 1e-6);
        assert!((PenSnap { angle_deg: f32::NAN, ..PenSnap::default() }.angle() - 15f32.to_radians()).abs() < 1e-6);
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    /// A stitched path between two UV islands is drawn straight between its points in the
    /// 3D view, not along the UV curve through the gap between the islands.
    #[test]
    fn a_surface_path_over_a_seam_is_drawn_straight_between_its_points() {
        let anchors = vec![subcraft_doc::PenAnchor::new(Vec2::new(0.1, 0.5)), subcraft_doc::PenAnchor::new(Vec2::new(0.9, 0.5))];
        let stamp = Some(subcraft_doc::PathStamp { surface: true, ..Default::default() });
        let mut path = PenPath { anchors, closed: false, radius: 0.01, hardness: 1.0, opacity: 1.0, values: Default::default(), kind: subcraft_doc::PathKind::Paint, stamp, ribbon: None };
        // Two islands: u < 0.4 on screen at x = 100 u, u > 0.6 far away at x = 1000 + 100 u; nothing between.
        let islands = |uv: Vec2| if uv.x < 0.4 { Some(Pos2::new(uv.x * 100.0, 0.0)) } else if uv.x > 0.6 { Some(Pos2::new(1000.0 + uv.x * 100.0, 0.0)) } else { None };
        assert_eq!(seam_aware_line(&path, &islands), Some(vec![Some(Pos2::new(10.0, 0.0)), Some(Pos2::new(1090.0, 0.0))]));
        // Islands that touch in UV but are apart on the model: the jump is seen on screen.
        let jump = |uv: Vec2| Some(if uv.x < 0.5 { Pos2::new(uv.x * 100.0, 0.0) } else { Pos2::new(1000.0 + uv.x * 100.0, 0.0) });
        assert_eq!(seam_aware_line(&path, &jump).map(|l| l.len()), Some(2));
        // On one island the curve itself is drawn.
        let one = |uv: Vec2| Some(Pos2::new(uv.x * 100.0, uv.y * 100.0));
        assert_eq!(seam_aware_line(&path, &one).map(|l| l.len()), Some(33));
        // Other paths keep their own line.
        path.stamp = Some(subcraft_doc::PathStamp::default());
        assert_eq!(seam_aware_line(&path, &islands), None);
    }

    fn drawn_path(state: &UiState) -> PenPath {
        let subcraft_doc::LayerContent::Paint(p) = &state.session.selected_layer().unwrap().content else { panic!("a paint layer") };
        p.path.clone().expect("a path layer")
    }

    fn click(state: &mut UiState, uv: Vec2) {
        refresh_style(state);
        state.pen.begin(&state.session, uv, None).unwrap();
        state.pen.release(&state.session).unwrap();
        while state.pen.poll(&mut state.session, 1 << 20).unwrap() {}
    }

    /// Stitches with the Pen: choose the stitch first (the row in Properties or a Stitch brush
    /// in the Shelf), then click. A Stitch brush clicked in the Shelf used to switch the Pen to
    /// the Brush tool, and the only way to a stitched path was a "Choose..." menu on a finished one.
    #[test]
    fn a_stitch_is_chosen_before_drawing_and_from_the_shelf() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        let saddle = subcraft_app::stitch::find("Stitch: Saddle").unwrap();
        choose_stitch(&mut state, Some(saddle), false, 0.0);
        assert_eq!(state.pen.style.map(|s| s.stitch.name), Some("Stitch: Saddle"));
        click(&mut state, Vec2::new(0.2, 0.3));
        click(&mut state, Vec2::new(0.6, 0.3));
        let path = drawn_path(&state);
        assert_eq!(stitch_of(&state, &path).map(|s| s.name), Some("Stitch: Saddle"));
        assert_eq!(path.anchors.len(), 2);

        // A Stitch brush from the Shelf while the Pen is in use: the Pen stays, and the path
        // being drawn takes the stitch.
        let cross = state.brush_presets.iter().find(|p| p.name == "Stitch: Cross").cloned().expect("the stitch brushes are in the Shelf");
        state.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&cross), 0.0);
        while state.pen.poll(&mut state.session, 1 << 20).unwrap() {}
        assert_eq!(state.tool, Tool::Pen, "the Pen is still the tool");
        let path = drawn_path(&state);
        assert_eq!(stitch_of(&state, &path).map(|s| s.name), Some("Stitch: Cross"));
        assert_eq!(path.anchors.len(), 2, "the points stay");

        // A finished path (Enter) is left alone by the next choice; the next path takes it.
        state.pen.finish_path();
        let zigzag = state.brush_presets.iter().find(|p| p.name == "Stitch: Zigzag").cloned().unwrap();
        state.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&zigzag), 0.0);
        assert_eq!(stitch_of(&state, &drawn_path(&state)).map(|s| s.name), Some("Stitch: Cross"), "the finished path keeps its stitch");
        click(&mut state, Vec2::new(0.2, 0.7));
        assert_eq!(stitch_of(&state, &drawn_path(&state)).map(|s| s.name), Some("Stitch: Zigzag"));

        // Plain line on the selected path: the stamp goes, and new paths are plain again.
        choose_stitch(&mut state, None, true, 0.0);
        while state.pen.poll(&mut state.session, 1 << 20).unwrap() {}
        assert_eq!(drawn_path(&state).stamp, None);
        assert!(state.pen.style.is_none());

        // Any other brush from the Shelf still goes to the Brush tool.
        let other = state.brush_presets.iter().find(|p| !p.name.starts_with("Stitch")).cloned().unwrap();
        state.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&other), 0.0);
        assert_ne!(state.tool, Tool::Pen, "{}", other.name);
    }

    /// The tool rail's Stitches button: one click from any tool to a pen that draws stitches,
    /// keeping a stitch that was chosen before. And the seam groove of a stitched path.
    #[test]
    fn the_stitches_button_starts_the_pen_with_a_stitch() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Brush;
        start_stitching(&mut state, 0.0);
        assert_eq!(state.tool, Tool::Pen);
        assert_eq!(state.pen.style.map(|s| s.stitch.name), Some("Stitch: Straight"));
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Whip"), false, 0.0);
        state.tool = Tool::Eraser;
        start_stitching(&mut state, 0.0);
        assert_eq!((state.tool, state.pen.style.map(|s| s.stitch.name)), (Tool::Pen, Some("Stitch: Whip")), "the last stitch is kept");
        // Every stitch has a tile, and the button draws.
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            stitch_row(ui, None);
            stitch_tool_button(ui, true, "Stitches");
        });
        out.textures_delta.clear();
        // A stitched path gets its seam groove as a second path layer, Height only.
        click(&mut state, Vec2::new(0.3, 0.3));
        click(&mut state, Vec2::new(0.6, 0.35));
        let path = drawn_path(&state);
        let layers = state.session.selected_texture_set().layers.len();
        let channels = state.session.channels();
        if let Some(groove) = subcraft_app::stitch::groove_path(&path, |k| channels.contains(&k)) {
            state.pen.add_path_layer(&mut state.session, groove, "Seam groove").unwrap();
            assert_eq!(state.session.selected_texture_set().layers.len(), layers + 1);
        }
    }

    /// A stitch tile: chosen before drawing it makes ribbon paths with its images, an imported
    /// one is found from any of its files, and a stitch tile gives way to a stitch again.
    #[test]
    fn a_stitch_tile_is_drawn_with_the_pen_and_imported_from_files() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        let sample = &sample_tiles()[0];
        let style = subcraft_app::stitch::sample_tile(&mut state.session, sample);
        choose_tile(&mut state, style, sample.name, false, 0.0);
        click(&mut state, Vec2::new(0.3, 0.3));
        click(&mut state, Vec2::new(0.6, 0.35));
        let path = drawn_path(&state);
        assert_eq!(path.kind, subcraft_doc::PathKind::Ribbon);
        assert_eq!(path.ribbon.unwrap().image, style.image);
        assert!(subcraft_app::stitch::tile_of_path(&path).is_some() || !state.session.channels().contains(&subcraft_core::ChannelKind::Height));
        // The panel draws with a tile chosen and on a tile path.
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::panels::properties::show(&mut state, ui));
        out.textures_delta.clear();
        // Imported: three files with one name, picked by the height map.
        let dir = std::env::temp_dir().join(format!("subcraft_tile_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (file, rgb) in [("seam_color.png", [0.8f32, 0.2, 0.1]), ("seam_height.png", [0.7, 0.7, 0.7]), ("seam_normal.png", [0.5, 0.5, 1.0])] {
            let data: Vec<f32> = (0..8 * 4).flat_map(|_| rgb).collect();
            subcraft_image::save_image(&dir.join(file), 8, 4, 3, &data, subcraft_image::FileFormat::Png8).unwrap();
        }
        import_tile(&mut state, &dir.join("seam_height.png"), true, 0.0);
        while state.pen.poll(&mut state.session, 1 << 20).unwrap() {}
        let tile = state.pen.tile.expect("the imported tile is the pen's style");
        assert!(tile.image.is_some() && tile.height.is_some() && tile.normal.is_some(), "all three images were found: {tile:?}");
        assert_eq!(drawn_path(&state).ribbon.unwrap().image, tile.image, "the selected path took the tile");
        let _ = std::fs::remove_dir_all(&dir);
        // A stitch again.
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Cross"), false, 0.0);
        assert!(state.pen.tile.is_none());
    }

    /// The stitch choice outlives the project it was made in: its tip becomes a resource of
    /// the project that is open at the next click.
    #[test]
    fn the_chosen_stitch_follows_a_new_project() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Double"), false, 0.0);
        let old = state.pen.style.unwrap().tip.unwrap();
        state.session = subcraft_app::Session::sample();
        assert!(state.session.resources().get(old).is_none());
        click(&mut state, Vec2::new(0.3, 0.3));
        let path = drawn_path(&state);
        assert_eq!(stitch_of(&state, &path).map(|s| s.name), Some("Stitch: Double"));
    }

    /// The Pen tool's Properties show the stitch row before any path exists, and on a path.
    /// Seen in the app (2026-11-24): a row changed from Straight to Cross kept the layer name
    /// "Stitch: Straight". The layer follows the stitch, in the same undo step, unless the user
    /// named it.
    #[test]
    fn a_restyled_row_takes_the_name_of_its_new_stitch() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Straight"), false, 0.0);
        click(&mut state, Vec2::new(0.3, 0.3));
        click(&mut state, Vec2::new(0.5, 0.3));
        let name = |state: &UiState| state.session.selected_layer().unwrap().name.clone();
        let settle = |state: &mut UiState| while state.pen.poll(&mut state.session, 1 << 20).unwrap() {};
        settle(&mut state);
        assert_eq!(name(&state), "Stitch: Straight");
        let steps = state.session.history().cursor();
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Cross"), true, 0.0);
        settle(&mut state);
        assert_eq!(name(&state), "Stitch: Cross");
        assert_eq!(stitch_of(&state, &drawn_path(&state)).map(|s| s.name), Some("Stitch: Cross"));
        assert_eq!(state.session.history().cursor(), steps + 1, "the name changes with the stitch, in one undo step");
        // A sample tile: "Stitch tile". Back to a plain line: "Pen path".
        let tile = subcraft_app::stitch::sample_tile(&mut state.session, &sample_tiles()[0]);
        choose_tile(&mut state, tile, "Tile: Saddle Leather", true, 0.0);
        settle(&mut state);
        assert_eq!(name(&state), "Stitch tile");
        // A name the user gave stays.
        let layer = state.session.selected_layer().unwrap().id;
        state.session.execute(subcraft_app::Command::Rename { layer, name: "Collar seam".into() }).unwrap();
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Zigzag"), true, 0.0);
        settle(&mut state);
        assert_eq!(name(&state), "Collar seam");
        assert_eq!(stitch_of(&state, &drawn_path(&state)).map(|s| s.name), Some("Stitch: Zigzag"));
    }

    #[test]
    fn the_stitch_row_is_drawn_with_and_without_a_path() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let frame = |state: &mut UiState| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::panels::properties::show(state, ui));
            out.textures_delta.clear();
        };
        frame(&mut state);
        choose_stitch(&mut state, subcraft_app::stitch::find("Stitch: Straight"), false, 0.0);
        frame(&mut state);
        click(&mut state, Vec2::new(0.3, 0.3));
        click(&mut state, Vec2::new(0.5, 0.3));
        frame(&mut state);
        assert_eq!(stitch_of(&state, &drawn_path(&state)).map(|s| s.name), Some("Stitch: Straight"), "drawing the panel changes nothing");
    }

    /// The Auto Stitcher panel is drawn with the Pen tool, and its button adds rows of the
    /// chosen stitch along the sample crate's UV seams as path layers in one folder.
    #[test]
    fn the_auto_stitcher_places_the_chosen_stitch_along_the_seams() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        start_stitching(&mut state, 0.0);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| crate::panels::properties::show(&mut state, ui));
        out.textures_delta.clear();
        let paths = |state: &UiState| {
            let mut found = Vec::new();
            state.session.selected_texture_set().walk(|l, _| if let subcraft_doc::LayerContent::Paint(p) = &l.content && let Some(path) = &p.path { found.push(path.clone()); });
            found
        };
        assert!(paths(&state).is_empty());
        assert!(state.status.as_ref().is_some_and(|(s, _)| s.contains("Auto Stitcher") && s.contains("click points")), "the Stitches button says what to do next: {:?}", state.status);
        place_auto_stitches(&mut state, 1.0);
        let made = paths(&state);
        assert!(made.len() > 1, "{:?}", state.status);
        assert!(made.iter().all(|p| stitch_of(&state, p).map(|s| s.name) == Some("Stitch: Straight")), "every row is the chosen stitch");
        assert_eq!(state.session.selected_layer().map(|l| l.name.as_str()), Some("Auto stitches"));
        assert!(state.status.as_ref().is_some_and(|(s, _)| s.contains("rows of stitches added")), "{:?}", state.status);
        // The mask edge needs a layer with a mask: the folder has none, and the status says so.
        state.auto_stitch.along = subcraft_app::auto_stitch::StitchAlong::MaskEdge;
        place_auto_stitches(&mut state, 2.0);
        assert_eq!(paths(&state).len(), made.len());
        assert!(state.status.as_ref().is_some_and(|(s, _)| s.contains("no mask")), "{:?}", state.status);
    }

    /// QA 2026-11: the pen keys (Enter, Escape, Delete, Backspace) had no modal check: they
    /// acted behind the unsaved-changes prompt and New Project, and took the dialog's Enter.
    #[test]
    fn pen_keys_do_nothing_behind_a_modal_window() {
        let mut state = UiState::new(subcraft_app::Session::sample(), None);
        state.tool = Tool::Pen;
        let ctx = egui::Context::default();
        let enter_left = |state: &mut UiState| {
            let events = vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }];
            let mut left = None;
            let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                keyboard(state, ui.ctx(), 0.0);
                left = Some(ui.input(|i| i.key_pressed(egui::Key::Enter)));
            });
            out.textures_delta.clear();
            left.unwrap()
        };
        state.confirm = Some(crate::dialogs::Pending::Close);
        assert!(enter_left(&mut state), "the dialog keeps its Enter");
        state.confirm = None;
        state.new_project.open = true;
        assert!(enter_left(&mut state), "New Project keeps its Enter");
        state.new_project.open = false;
        assert!(!enter_left(&mut state), "without a modal window the pen takes Enter");
    }
}
