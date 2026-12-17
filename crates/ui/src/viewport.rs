//! 3D viewport: renders the session, handles navigation, painting and the brush cursor.

use egui::{Color32, PointerButton, Pos2, Rect, Sense, Stroke, Ui};
use glam::Vec2;
use subcraft_paint::StrokeMode;
use subcraft_render::wgpu_api as wgpu;

use crate::state::{Tool, UiState};
use crate::theme::{self, ACCENT};
use crate::icons;

/// Most border edges tested for visibility when outlining a drop target (one ray each).
const DROP_OUTLINE_EDGES: usize = 6000;

/// Screen segments of a part's border, hidden edges left out. The edges and their visibility
/// are computed once per part and camera (a ray per edge), then only projected.
fn drop_outline(state: &mut UiState, part: subcraft_app::PartKey, camera: &subcraft_app::Camera, rect: Rect, pixel_scale: Vec2) -> Vec<[Pos2; 2]> {
    if !state.drop_outline.as_ref().is_some_and(|(k, c, _)| *k == part && c == camera) {
        let all = state.session.part_outline(part);
        let stride = all.len().div_ceil(DROP_OUTLINE_EDGES).max(1);
        let tolerance = state.session.scene().mesh.bounds.diagonal() * 0.01;
        let visible = all
            .into_iter()
            .step_by(stride)
            .filter(|[a, b]| {
                let mid = (*a + *b) * 0.5;
                camera.project(mid).and_then(|s| state.session.pick(camera, s.truncate())).is_some_and(|hit| hit.position.distance(mid) <= tolerance)
            })
            .collect();
        state.drop_outline = Some((part, *camera, visible));
    }
    let Some((_, _, edges)) = &state.drop_outline else { return Vec::new() };
    let to_pos = |p: glam::Vec3| camera.project(p).map(|s| rect.min + egui::vec2(s.x / pixel_scale.x, s.y / pixel_scale.y));
    edges.iter().filter_map(|[a, b]| Some([to_pos(*a)?, to_pos(*b)?])).collect()
}

/// Text on a translucent dark plate, anchored at `pos`; returns the plate rect.
pub(crate) fn pill(painter: &egui::Painter, pos: Pos2, align: egui::Align2, text: &str, color: Color32) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), theme::font(11.5), color);
    let size = galley.size() + egui::vec2(16.0, 10.0);
    let rect = align.anchor_size(pos, size);
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(150));
    painter.galley(rect.min + egui::vec2(8.0, 5.0), galley, color);
    rect
}

/// Physical pixels of a view `points` large at `ppp` pixels per point; never zero.
pub fn physical_size(points: [f32; 2], ppp: f32) -> [u32; 2] {
    points.map(|p| (p * ppp).round().max(1.0) as u32)
}

#[cfg(test)]
mod size_tests {
    use super::physical_size;
    use subcraft_render::fit_target_size;

    /// Issue #74: a 2880x1920 panel at every common scale; the viewport texture must stay
    /// within an 8192 device limit, and nothing changes at 100%.
    #[test]
    fn viewport_target_fits_the_device_limit_at_every_scale() {
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 3.0] {
            let points = [2880.0 / scale, 1920.0 / scale];
            let physical = physical_size(points, scale);
            assert!(physical[0].abs_diff(2880) <= 1 && physical[1].abs_diff(1920) <= 1, "{scale}: {physical:?}");
            let fitted = fit_target_size(physical, 8192);
            assert_eq!(fitted, physical, "normal sizes are untouched at {scale}");
            // a window restored at physical-size-in-points (the reported 9375 px case)
            let wide = physical_size([6250.0 * scale / 1.5, 1920.0 / scale], scale);
            let fitted = fit_target_size(wide, 8192);
            assert!(fitted.iter().all(|&s| (1..=8192).contains(&s)), "{scale}: {fitted:?}");
        }
        assert_eq!(fit_target_size([9375, 1200], 8192), [8192, 1200]);
        assert_eq!(fit_target_size([8272, 1200], 8192), [8192, 1200]);
        assert_eq!(physical_size([0.0, 0.2], 1.5), [1, 1]);
    }
}

fn primary_or_other_pressed(ui: &Ui) -> bool {
    ui.input(|i| i.pointer.any_pressed())
}

pub fn show(state: &mut UiState, ui: &mut Ui) {
    crate::viewport_bar::show(ui, state);
    state.camera.orthographic = state.recovery.prefs.viewport.orthographic;
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    state.hovered_3d = response.hovered();
    let ppp = ui.ctx().pixels_per_point();
    let size = physical_size([rect.width(), rect.height()], ppp);
    if size[0] < 8 || size[1] < 8 {
        return;
    }
    state.last_view_size = size;
    state.last_view_rect = rect;
    state.panel_scroll.add_view(rect, ui.layer_id());
    state.touch.add_view(rect, ui.layer_id(), crate::touch::ViewKind::View3d);
    let now = ui.input(|i| i.time);
    // Alt+H follows the selected layer's geometry mask.
    state.session.sync_excluded_view();
    // The render target is rounded to whole physical pixels. Map through that exact size,
    // rather than DPI alone, to keep picking/painting stable at fractional UI zoom factors.
    let pixel_scale = Vec2::new(size[0] as f32 / rect.width(), size[1] as f32 / rect.height());
    let to_screen = |p: Pos2| Vec2::new((p.x - rect.min.x) * pixel_scale.x, (p.y - rect.min.y) * pixel_scale.y);
    let (mods, scroll, delta, primary_pressed, primary_down, pointer) = ui.input(|i| {
        (i.modifiers, i.smooth_scroll_delta.y, i.pointer.delta(), i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.latest_pos())
    });
    // The press that closed the right-click Properties popup only closes it.
    let primary_pressed = primary_pressed && !state.view_props_swallow;

    // ----- stencil: hold S + drag (LMB rotate, MMB move, RMB scale); hold N to bypass ------------
    // Shift is the only modifier allowed with S: it snaps the rotation to quarter turns.
    let typing = ui.ctx().egui_wants_keyboard_input();
    let stencil_edit = stencil_input(state, ui, &response, rect, mods, delta);

    // ----- navigation: scheme from Preferences; mode changes mid-drag take over seamlessly -----
    use crate::nav::{NavDrag, NavInput, NavMode};
    let scheme = state.recovery.prefs.nav_scheme;
    if response.hovered() && scroll != 0.0 {
        state.camera.zoom(state.recovery.prefs.camera_speed.wheel_zoom(scroll));
    }
    let alt = mods.alt && scheme.alt_navigates();
    let nav_input = ui.input(|i| NavInput {
        primary: i.pointer.primary_down(),
        middle: i.pointer.middle_down(),
        secondary: i.pointer.secondary_down(),
        shift: i.modifiers.shift,
        ctrl: i.modifiers.ctrl || i.modifiers.command,
        alt: i.modifiers.alt,
    });
    if stencil_edit {
        state.nav_drag = None; // Drags belong to the stencil.
    } else if let Some(p) = pointer {
        let pos = Vec2::new(p.x, p.y);
        if state.nav_drag.is_none() && primary_or_other_pressed(ui) && response.hovered() {
            state.nav_drag = NavDrag::begin_with(scheme, &state.recovery.prefs.custom_mouse, nav_input, pos);
            state.orbit_free = None;
            // An orbit that starts over the model turns around that point (issue #115); over the
            // background the previous point is kept.
            if state.recovery.prefs.orbit_around_cursor
                && state.nav_drag.is_some_and(|d| matches!(d.mode(), NavMode::Orbit | NavMode::OrbitSnap))
                && let Some(hit) = state.session.pick(&state.camera.paint_camera(size), to_screen(p))
            {
                state.orbit_pivot = Some(hit.position);
            }
            // Blender scheme: Alt+MMB click centers the view on the point under the cursor.
            if scheme == crate::nav::NavScheme::Blender && nav_input.alt && nav_input.middle
                && let Some(hit) = state.session.pick(&state.camera.paint_camera(size), to_screen(p))
            {
                state.camera.target = hit.position;
                state.orbit_pivot = None;
            }
        } else if let Some(drag) = state.nav_drag.as_mut() {
            let pivot = state.orbit_pivot.filter(|_| state.recovery.prefs.orbit_around_cursor).unwrap_or(state.camera.target);
            match drag.step_with(scheme, &state.recovery.prefs.custom_mouse, nav_input, pos) {
                Some((mode, d)) => {
                    // Settings > General > Camera speeds.
                    let speed = state.recovery.prefs.camera_speed;
                    let turn = speed.orbit(d);
                    if mode != NavMode::OrbitSnap { state.orbit_free = None; }
                    match mode {
                        NavMode::Orbit if state.recovery.prefs.viewport.free_rotation => state.camera.free_orbit_around(pivot, turn.x, turn.y),
                        NavMode::Orbit => state.camera.orbit_around(pivot, turn.x, turn.y),
                        NavMode::OrbitSnap => {
                            let (yaw, pitch) = state.orbit_free.unwrap_or((state.camera.yaw, state.camera.pitch));
                            let free = (yaw - turn.x * 0.008, (pitch + turn.y * 0.008).clamp(-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2));
                            state.orbit_free = Some(free);
                            let step = std::f32::consts::FRAC_PI_2;
                            state.camera.set_angles_around(pivot, crate::nav::snap_angle(free.0, step), crate::nav::snap_angle(free.1, step));
                        }
                        NavMode::Pan => state.camera.pan(d.x * pixel_scale.x, d.y * pixel_scale.y, size[1] as f32),
                        NavMode::Zoom => state.camera.zoom(speed.drag_zoom(d)),
                        NavMode::Light => {
                            // Sideways turns the key light around the model, up and down tilts it
                            // (down to below the horizon: light from underneath).
                            state.light_yaw = (state.light_yaw + d.x * 0.01).rem_euclid(std::f32::consts::TAU);
                            state.light_pitch = (state.light_pitch - d.y * 0.01).clamp(-std::f32::consts::PI, std::f32::consts::PI);
                        }
                        NavMode::Environment => state.env.rotation_deg = crate::panels::shelf::wrap_rotation(state.env.rotation_deg + d.x * 0.5),
                        NavMode::None => {}
                    }
                }
                None => { state.nav_drag = None; state.orbit_free = None; }
            }
        }
    }
    // ----- touchscreen: 1 finger orbits, 2 pan / pinch / twist, 3 pan (issue #805) -----------
    if let Some(t) = state.touch.take(rect) {
        touch_camera(state, t, rect, size, pixel_scale);
    }
    // ----- Painter clicks that are not navigation: Ctrl+MMB focus, Ctrl+Alt+RMB texture set -----
    let ctrl = mods.ctrl || mods.command;
    let painter_nav = scheme == crate::nav::NavScheme::Painter;
    let (middle_pressed, secondary_pressed) = ui.input(|i| (i.pointer.button_pressed(PointerButton::Middle), i.pointer.button_pressed(PointerButton::Secondary)));
    let pick_set = painter_nav && ctrl && mods.alt && !mods.shift;
    if painter_nav && !stencil_edit && response.hovered() && let Some(p) = pointer {
        if middle_pressed && ctrl && !mods.alt && !mods.shift {
            match state.session.pick(&state.camera.paint_camera(size), to_screen(p)) {
                Some(hit) => {
                    let view = &mut state.recovery.prefs.viewport;
                    view.dof = true;
                    view.dof_focus_distance = Some(hit.depth.max(1e-4));
                    state.set_status(crate::i18n::tr("Focus set"), now);
                }
                None => state.set_status(crate::i18n::tr("Click the model to set the focus"), now),
            }
        }
        if secondary_pressed && pick_set
            && let Some(hit) = state.session.pick(&state.camera.paint_camera(size), to_screen(p))
            && let Some((id, name)) = state.session.document().texture_set_for_slot(hit.material_slot).map(|t| (t.id, t.name.clone()))
        {
            match state.session.execute(subcraft_app::Command::SelectTextureSet(id)) {
                Ok(()) => state.set_status(format!("Texture set: {name}"), now),
                Err(e) => state.set_status(e.to_string(), now),
            }
        }
    }

    // ----- Painter-style brush gestures: Ctrl+RMB drag = size / hardness, Ctrl+LMB drag = flow / angle -----
    let gesture_ok = !stencil_edit && !typing && !(state.bake.open || state.bake.job.is_some());
    let lmb_adjust = brush_gestures(state, &response, mods, delta, gesture_ok && !state.painting);
    let v_down = ui.input(|i| i.key_down(egui::Key::V)) && !typing && !mods.any();

    // Imported cameras: a locked one ignores the navigation above, an unlocked one hands over.
    crate::view_extras::follow_camera(state);
    let camera = state.camera.paint_camera(size);
    // Auto-focus: the depth of field focuses on whatever is at the centre of the view.
    if !(state.bake.open || state.bake.job.is_some()) && state.recovery.prefs.viewport.dof && state.recovery.prefs.viewport.dof_autofocus
        && let Some(hit) = state.session.pick(&camera, glam::Vec2::new(size[0] as f32 * 0.5, size[1] as f32 * 0.5))
    {
        state.recovery.prefs.viewport.dof_focus_distance = Some(hit.depth.max(1e-4));
    }

    // Right-click (no drag): the Properties popup at the cursor, part actions in its header.
    if response.secondary_clicked() && !stencil_edit && !pick_set && crate::view_props::opens(state, mods) && let Some(p) = pointer {
        state.context_part = state.session.surface_target(&camera, to_screen(p), state.parts_kind);
        crate::view_props::open(state, p, crate::view_props::View::View3d);
    }
    if response.hovered() && !typing && !mods.any() {
        let target = pointer.and_then(|p| state.session.surface_target(&camera, to_screen(p), state.parts_kind));
        // With a quick mask, I inverts it (Painter) instead of isolating the part under the cursor.
        let quick = state.session.quick_mask().is_some();
        for (key, action) in [(egui::Key::I, subcraft_app::PartAction::Isolate), (egui::Key::H, subcraft_app::PartAction::Hide)] {
            if quick && key == egui::Key::I { continue; }
            if ui.input(|i| i.key_pressed(key)) && let Some(target) = target { crate::panels::parts::apply(state, target, action, now); }
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) { state.session.show_all_parts(); }
    }

    // ----- drops from the shelf: apply to the texture set under the cursor --------------------
    if let Some(item) = response.dnd_release_payload::<crate::panels::shelf::ShelfDrag>() {
        if let Some(p) = pointer
            && let Some(pick) = state.session.pick(&camera, to_screen(p))
            && let Some(ts) = state.session.document().texture_set_for_slot(pick.material_slot).map(|t| t.id)
        {
            let _ = state.session.execute(subcraft_app::Command::SelectTextureSet(ts));
        }
        // Ctrl (Painter): the new layer shows only on the part under the cursor (geometry mask).
        let part = if (mods.command || mods.ctrl) && !mods.alt { pointer.and_then(|p| state.session.surface_target(&camera, to_screen(p), state.parts_kind)) } else { None };
        // Painter: with a baked ID map, Ctrl masks the new layer to the ID colour under the
        // cursor (an ID colour mask) rather than to the geometry part.
        let id_drop = part.as_ref().and_then(|_| pointer).and_then(|p| state.session.pick(&camera, to_screen(p)))
            .and_then(|pick| state.session.document().texture_set_for_slot(pick.material_slot).map(|ts| (ts.id, pick.uv)))
            .filter(|(ts, _)| state.session.has_id_map(*ts));
        let before = state.session.selection().layer;
        // Painter's quick setup: a texture dropped on the model asks which channel it fills.
        let texture = match *item {
            crate::panels::shelf::ShelfDrag::Texture(i) if !mods.alt && part.is_none() => state.textures.items.get(i).map(|t| t.path.clone()),
            _ => None,
        };
        if let (Some(path), Some(p)) = (texture, pointer) {
            // Where it landed, with the view's up direction, to place it there as a decal.
            let spot = state.session.pick(&camera, to_screen(p)).map(|pick| subcraft_app::decal::DecalSpot { position: pick.position, normal: pick.normal, up: camera.right().cross(camera.forward()) });
            state.drop_channel_menu = Some((p, path, spot));
        } else {
        // Alt: apply in place to the selected layer (alphas: brush tip unless Alt).
        crate::panels::shelf::apply_shelf_item_with(state, *item, mods.alt, now);
        let added = state.session.selection().layer.filter(|l| Some(*l) != before);
        if let (Some((ts, uv)), Some(_)) = (id_drop, added)
            && state.session.selection().texture_set == ts
        {
            match state.session.mask_selected_by_id_color(ts, uv) {
                Ok(()) => state.set_status("Added on the ID colour under the cursor only (an ID colour mask)", now),
                Err(e) => state.set_status(e.to_string(), now),
            }
        } else if let (Some(target), Some(layer)) = (part, added)
            && state.session.selection().texture_set == target.texture_set
        {
            let parts = subcraft_doc::PartMask::for_kind(target.part.kind, [target.part.id]);
            match state.session.execute(subcraft_app::Command::SetParts { layer, parts: Some(parts) }) {
                Ok(()) => state.set_status(format!("Added on one {} only (its geometry mask)", target.part.kind.label().trim_end_matches('s').to_lowercase()), now),
                Err(e) => state.set_status(e.to_string(), now),
            }
        }
        }
    }
    drop_channel_menu(state, ui, now);
    // An environment tile dropped on the view becomes the environment map.
    if let Some(env) = response.dnd_release_payload::<crate::panels::shelf::EnvironmentDrag>()
        && let Some(name) = state.library.environments.get(env.0).map(|e| e.name.clone())
    {
        state.env.choose(&state.library, env.0);
        state.set_status(format!("Environment: {name}"), now);
    }
    let env_hover = response.dnd_hover_payload::<crate::panels::shelf::EnvironmentDrag>().is_some();
    let drop_hover = response.dnd_hover_payload::<crate::panels::shelf::ShelfDrag>().map(|d| *d);

    // ----- part picking: clicks show / hide the selected layer on mesh parts ----------------------
    let bake_mode = state.bake.open || state.bake.job.is_some();
    // Symmetry manipulator: a press on a handle moves the mirror plane / radial axis instead of painting.
    // Not with the Pen, whose handles are not drawn either (QA 2026-11: an invisible handle took
    // the press that should place an anchor, and the drag moved the mirror plane).
    let symmetry_grab = !bake_mode && !alt && !stencil_edit && state.tool != Tool::Pen
        && crate::symmetry_view::manipulate(state, ui, &response, rect, pixel_scale, &camera, primary_pressed, primary_down, pointer);
    let primary_pressed = primary_pressed && !symmetry_grab;
    // Warp projection grid of the selected fill layer: presses on it edit the grid, not paint.
    let warp_grab = !bake_mode && !alt && !stencil_edit
        && crate::warp_view::manipulate(state, ui, &response, rect, pixel_scale, &camera, primary_pressed, primary_down, pointer);
    let primary_pressed = primary_pressed && !warp_grab;
    // Manipulator of the selected fill layer's 3D projection: presses on its handles move,
    // turn or scale the projection box.
    let gizmo_grab = !bake_mode && !alt && !stencil_edit
        && crate::projection_gizmo::manipulate(state, ui, &response, rect, pixel_scale, &camera, primary_pressed, primary_down, pointer);
    let primary_pressed = primary_pressed && !gizmo_grab;
    // Issue #740: a click on the axis indicator looks straight down that axis (Ctrl: from the
    // other end; clicking the axis already looked down turns to the opposite side).
    let axis_hit = (!bake_mode && !stencil_edit && !state.painting && state.recovery.prefs.viewport.axis_indicator && response.hovered())
        .then_some(pointer).flatten()
        .and_then(|p| axis_indicator_hit(state.camera.view(), axis_indicator_centre(rect), p));
    if let Some((axis, negative)) = axis_hit {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if primary_pressed && !alt {
            let view = crate::orbit::AxisView::clicked(axis, negative != (mods.ctrl || mods.command), state.camera.axis_view());
            state.camera.set_axis_view(view);
            state.set_status(axis_view_name(view), now);
        }
    }
    let primary_pressed = primary_pressed && axis_hit.is_none();
    let parts_picking = !bake_mode && state.picking_parts && state.session.selected_layer().is_some() && !state.painting;
    // ----- ID Color Mask eyedropper: clicks add the ID map color under the cursor ------------
    let id_picking = !bake_mode && !state.painting
        && state.picking_id_color.is_some_and(|(layer, _)| state.session.selected_texture_set().find(layer).is_some());
    if state.picking_id_color.is_some() && (!id_picking || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        state.picking_id_color = None;
    }
    if id_picking && primary_pressed && response.hovered() && !alt && !stencil_edit
        && let (Some((layer, effect)), Some(p)) = (state.picking_id_color, pointer)
    {
        match state.session.pick_id_color(layer, effect, &camera, to_screen(p)) {
            Ok(Some(_)) => state.set_status("ID color added. Click more parts, Esc when done.", now),
            Ok(None) if !state.session.has_id_map(state.session.selection().texture_set) => state.set_status("No ID map baked for this texture set: bake one in Bake Mesh Maps.", now),
            Ok(None) => state.set_status("Nothing added: missed the model or that ID color is already picked.", now),
            Err(e) => state.set_status(format!("ID Color Mask: {e}"), now),
        }
    }
    // Alt+click (a click, not an Alt+drag orbit) takes the clicked part's ID color out (#774).
    if id_picking && alt && response.hovered() && !stencil_edit && ui.input(|i| i.pointer.primary_clicked())
        && let (Some((layer, effect)), Some(p)) = (state.picking_id_color, pointer)
    {
        match state.session.unpick_id_color(layer, effect, &camera, to_screen(p)) {
            Ok(Some(_)) => state.set_status("ID color removed. Alt+click more parts, Esc when done.", now),
            Ok(None) => state.set_status("Nothing removed: missed the model or that part is not in the mask.", now),
            Err(e) => state.set_status(format!("ID Color Mask: {e}"), now),
        }
    }
    if id_picking && response.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair); }
    // ----- ID color editor eyedropper: clicks select the ID color under the cursor --------------
    let palette_picking = !bake_mode && !state.painting && !id_picking && state.picking_id_palette;
    if state.picking_id_palette && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.picking_id_palette = false;
    }
    if palette_picking && primary_pressed && response.hovered() && !alt && !stencil_edit && let Some(p) = pointer {
        // The color of the ID map the editor shows (an additional one, issue #733).
        let hit = state.session.texture_uv_under(&camera, to_screen(p))
            .and_then(|(ts, uv)| Some((ts, state.session.id_map_color_in(ts, crate::panels::id_colors::palette_map(state, ts), uv)?)));
        match hit {
            Some((ts, color)) => {
                if state.session.selection().texture_set != ts { let _ = state.session.execute(subcraft_app::Command::SelectTextureSet(ts)); }
                crate::panels::id_colors::picked(state, ts, color, now);
            }
            None => state.set_status("No ID color there: missed the model, or this part has no ID map.", now),
        }
    }
    if palette_picking && response.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair); }
    // ----- text tool: the next click places the selected text layer or stamps the draft text ------
    let text_armed = !bake_mode && !state.painting && state.text.armed.is_some();
    if text_armed && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.text.armed = None;
    } else if text_armed {
        if response.hovered() { ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair); }
        if primary_pressed && response.hovered() && !alt && let Some(p) = pointer {
            let sp = to_screen(p);
            let result = match state.text.armed {
                Some(crate::text_panel::Armed::PlaceDecal) => state.session.place_selected_text_at(&camera, sp),
                Some(crate::text_panel::Armed::StampProjected) => match state.text.draft.clone() {
                    Some(d) => state.session.stamp_text_projected(&camera, sp, &d.font, &d.style, state.text.stamp_size, state.text.stamp_angle),
                    None => Ok(()),
                },
                None => Ok(()),
            };
            match result {
                Ok(()) => { state.gpu_dirty = true; state.text.armed = None; }
                Err(e) => state.set_status(format!("Text: {e}"), now),
            }
        }
    }
    // ----- depth of field focus picker: the next click on the model sets the focus distance --------
    // Ctrl + middle click focuses on the point under the cursor (the Display Settings' shortcut).
    if !bake_mode && !state.painting && response.hovered() && mods.command && !mods.shift && !mods.alt
        && ui.input(|i| i.pointer.button_clicked(egui::PointerButton::Middle))
        && let Some(p) = pointer
        && let Some(hit) = state.session.pick(&camera, to_screen(p))
    {
        state.recovery.prefs.viewport.dof_focus_distance = Some(hit.depth.max(1e-4));
        state.set_status(crate::i18n::tr("Focus set"), now);
    }
    let focus_picking = !bake_mode && !state.painting && state.picking_focus && state.recovery.prefs.viewport.dof;
    if focus_picking && primary_pressed && response.hovered() && let Some(p) = pointer {
        if let Some(hit) = state.session.pick(&camera, to_screen(p)) {
            state.recovery.prefs.viewport.dof_focus_distance = Some(hit.depth.max(1e-4));
            state.set_status(crate::i18n::tr("Focus set"), now);
        } else {
            state.set_status(crate::i18n::tr("Click the model to set the focus"), now);
        }
        state.picking_focus = false;
    } else if state.picking_focus && (!focus_picking || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        state.picking_focus = false;
    }
    let gizmo_busy = !bake_mode && !state.painting && !text_armed && text_gizmo(state, ui, &camera, rect, size_scale(rect, &camera), now);
    let picking = parts_picking || id_picking || palette_picking || text_armed || focus_picking || gizmo_busy;
    if state.picking_parts && (!picking || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        state.picking_parts = false;
    }
    let hovered_part = if parts_picking { pointer.and_then(|p| state.session.part_at(&camera, to_screen(p))) } else { None };
    // Geometry mask editing: a click shows / hides the layer on the part under the cursor, a drag
    // adds every part the box touches (Ctrl+drag removes them).
    if parts_picking && primary_pressed && response.hovered() && !alt && !stencil_edit && let Some(p) = pointer {
        // A layer without a geometry mask gets one of the kind chosen in the Parts panel.
        state.session.set_new_mask_kind(state.parts_kind);
        state.parts_box = Some(p);
    }
    if let Some(start) = state.parts_box {
        if !parts_picking || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.parts_box = None;
        } else if !primary_down {
            state.parts_box = None;
            let end = pointer.unwrap_or(start);
            if let Some(layer) = state.session.selected_layer().map(|l| l.id) {
                let result = if crate::view_props::is_box_drag(start, end) {
                    let parts = state.session.parts_in_screen_box(&camera, to_screen(start), to_screen(end));
                    if parts.is_empty() { Err("the box touched no part of the selected texture set".to_string()) }
                    else { state.session.set_layer_parts(layer, &parts, !(mods.command || mods.ctrl)).map_err(|e| e.to_string()) }
                } else {
                    match state.session.part_at(&camera, to_screen(start)) {
                        Some(part) => state.session.toggle_layer_part(layer, part).map_err(|e| e.to_string()),
                        None => Err("click a part of the selected texture set".to_string()),
                    }
                };
                if let Err(e) = result { state.set_status(format!("Parts: {e}"), now); }
            }
        }
    }

    // ----- painting ----------------------------------------------------------------------------
    // `stroke_pressure` is this frame's contact force: a quick pen tap can touch down, press and
    // lift within one frame, and its dab must use the tap's force, not the reset after release.
    let (stroke_pressure, carried) = ui.input(|i| pen_pressure(&i.events, state.pen_pressure));
    state.pen_pressure = carried;
    // The toolbar's pressure curve (a mouse reports 1, which every curve keeps).
    let stroke_pressure = state.recovery.prefs.viewport.pressure_curve.apply(stroke_pressure);
    // Alt+click on a pen point deletes it (issue #797). Alt+drag still orbits: only a press and
    // release on the same point, without moving, deletes.
    if !bake_mode && state.tool == Tool::Pen && !stencil_edit && !typing && let Some(p) = pointer {
        let id = egui::Id::new("pen_alt_press");
        if alt && primary_pressed && response.hovered() {
            let map = |uv: Vec2| pen_position(state, &camera, rect, uv);
            let anchor = state.pen.preview(&state.session).and_then(|path| crate::pen::hit(path, None, p, map))
                .filter(|h| h.handle == subcraft_app::pen::Handle::Anchor).map(|h| h.anchor);
            ui.data_mut(|d| match anchor {
                Some(a) => { d.insert_temp(id, (a, p)); }
                None => { d.remove::<(subcraft_core::AnchorId, Pos2)>(id); }
            });
        } else if !primary_down && let Some((a, start)) = ui.data(|d| d.get_temp::<(subcraft_core::AnchorId, Pos2)>(id)) {
            ui.data_mut(|d| d.remove::<(subcraft_core::AnchorId, Pos2)>(id));
            if alt && start.distance(p) < 4.0 {
                match state.pen.delete_point(&state.session, a) {
                    Ok(()) => state.set_status("Pen point deleted", now),
                    Err(e) => state.set_status(format!("Pen: {e}"), now),
                }
            }
        }
    }
    if !bake_mode && state.tool == Tool::Pen && !picking && !alt && !stencil_edit && !typing && let Some(p) = pointer {
            if primary_pressed && response.hovered() {
                let map = |uv: Vec2| pen_position(state, &camera, rect, uv);
                // Hidden tangent handles cannot be grabbed.
                let handles = state.pen.selected_anchor().filter(|_| state.pen_display.tangents);
                let hit = state.pen.preview(&state.session).and_then(|path| crate::pen::hit(path, handles, p, map));
                let anchor = hit.filter(|h| h.handle == subcraft_app::pen::Handle::Anchor).map(|h| h.anchor);
                // A second press on the same point within a double-click: corner / smooth.
                let last_id = egui::Id::new("pen_last_press");
                let last: Option<(subcraft_core::AnchorId, f64)> = ui.data(|d| d.get_temp(last_id));
                let double = anchor.is_some_and(|a| last.is_some_and(|(l, t)| l == a && now - t < 0.4));
                ui.data_mut(|d| match anchor {
                    Some(a) => {
                        d.insert_temp(last_id, (a, now));
                    }
                    None => {
                        d.remove::<(subcraft_core::AnchorId, f64)>(last_id);
                    }
                });
                // A click on the curve itself (not a point) inserts a point there.
                let on_curve = if hit.is_none() { state.pen.preview(&state.session).and_then(|path| crate::pen::curve_hit(path, p, map)) } else { None };
                // A click on another path's curve selects that path.
                let other = if hit.is_none() && on_curve.is_none() {
                    let current = state.session.selection().layer;
                    crate::paths_panel::path_layers(state).into_iter().filter(|(id, _, visible)| *visible && Some(*id) != current).find_map(|(id, _, _)| {
                        crate::paths_panel::path_of(state, id).and_then(|path| crate::pen::curve_hit(&path, p, map)).map(|_| id)
                    })
                } else { None };
                let ctrl = mods.ctrl || mods.command;
                let result = match (anchor, on_curve, other) {
                    (Some(a), _, _) if double => state.pen.toggle_point(&state.session, a),
                    (Some(a), _, _) if !ctrl && state.pen.closes_on(&state.session, a) => state.pen.close_path(&state.session),
                    (None, Some((segment, t)), _) => state.pen.insert_point(&state.session, segment, t),
                    (None, None, Some(layer)) => state.session.execute(subcraft_app::Command::SelectLayer(Some(layer))),
                    // A press off the model starts a rectangle selection of points.
                    (None, None, None) if hit.is_none() && state.session.pick(&camera, to_screen(p)).is_none() => {
                        ui.data_mut(|d| d.insert_temp(pen_box_id(), p));
                        Ok(())
                    }
                    _ => {
                        // Adding a point: Ctrl snaps the direction from the previous point to
                        // 15 degree steps; Shift keeps the new point straight (no tangents).
                        let mut at = if hit.is_none() { pen_snapped(state, &camera, rect, pixel_scale, p) } else { p };
                        if hit.is_none() && ctrl && let Some(prev) = pen_last_point(state, &camera, rect) {
                            at = snap_angle(prev, p, state.pen_snap.angle());
                        }
                        crate::pen::refresh_style(state);
                        let r = state.pen.begin_surface(&mut state.session, &camera, to_screen(at), hit);
                        if r.is_ok() && hit.is_none() && mods.shift {
                            state.pen.keep_new_point_straight();
                        }
                        r
                    }
                };
                if let Err(e) = result { state.set_status(format!("Pen: {e}"), now); }
            } else if primary_down && state.pen.is_editing() {
                // A moved point snaps to the model (tangent handles do not).
                let p = if state.pen.dragging_anchor() { pen_snapped(state, &camera, rect, pixel_scale, p) } else { p };
                state.pen.drag_surface_scaled(&state.session, &camera, to_screen(p), mods.shift, mods.ctrl || mods.command);
            }
            // Rectangle selection released: the points inside (Shift adds to the selection).
            if !primary_down && let Some(start) = ui.data(|d| d.get_temp::<egui::Pos2>(pen_box_id())) {
                ui.data_mut(|d| d.remove::<egui::Pos2>(pen_box_id()));
                let area = egui::Rect::from_two_pos(start, p);
                if area.width() < 3.0 && area.height() < 3.0 {
                    state.set_status("Pen: click the model to place a pen point, or drag a rectangle to select points", now);
                } else {
                    let ids: Vec<subcraft_core::AnchorId> = state.pen.preview(&state.session).map(|path| {
                        path.anchors.iter().filter(|a| pen_position(state, &camera, rect, a.position).is_some_and(|s| area.contains(s))).map(|a| a.id).collect()
                    }).unwrap_or_default();
                    state.pen.select_points(&state.session, &ids, mods.shift);
                }
            }
    }
    let paint_tool = !bake_mode && matches!(state.tool, Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Smudge | Tool::Projection) && !picking;
    // A colour picker waits for a colour from the model: this click answers it (no tool action),
    // with the material's value of the swatch's channel, as the Eyedropper tool takes it (issue
    // #804); unless the user chose to read the screen (then the window-wide pick reads it here).
    let colour_pick = crate::color_picker::pick_target(ui.ctx()).is_some() && !state.recovery.prefs.picker_reads_screen;
    if colour_pick {
        // This view answers picks on the model; the rest of the window reads the screen.
        crate::color_picker::set_model_rect(ui.ctx(), rect);
    }
    if colour_pick && response.hovered() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        crate::color_picker::cancel_pick(ui.ctx());
    } else if colour_pick && primary_pressed && response.hovered() && !alt && let Some(p) = pointer {
        match state.session.sample_channel_at(&camera, to_screen(p), crate::color_picker::pick_channel(ui.ctx())) {
            Some(c) => {
                crate::color_picker::deliver_value(ui.ctx(), c);
                state.set_status("Picked the colour from the model", now);
            }
            None => state.set_status("Click the model to pick a colour (Esc cancels)", now),
        }
    } else if !bake_mode && primary_pressed && response.hovered() && !alt && !stencil_edit && !picking && state.tool != Tool::Pen && !lmb_adjust {
        if let Some(p) = pointer {
            let sp = to_screen(p);
            match state.tool {
                Tool::Eyedropper => {
                    if state.session.sample_surface(&camera, sp, mods.shift) {
                        state.picked(if mods.shift { "Picked material" } else { "Picked color" }, now);
                    }
                }
                Tool::Clone if (mods.command && !mods.shift) || v_down => {
                    if state.session.set_clone_source(&camera, sp) { state.set_status("Clone source set: now paint where the copy should go", now); }
                    else { state.set_status(crate::keys::native("Ctrl+click the model to set the clone source"), now); }
                }
                Tool::PolygonFill => state.fill_box = Some(p),
                Tool::Shape => state.shape_box = Some(p),
                _ => {
                    if let Err(e) = state.session.prepare_surface_paint(&camera, sp) { state.set_status(format!("Parts: {e}"), now); }
                    state.session.brush.mode = match state.tool {
                        Tool::Eraser => StrokeMode::Erase,
                        Tool::Clone => StrokeMode::Clone,
                        Tool::Smudge => StrokeMode::Smudge,
                        _ => StrokeMode::Paint,
                    };
                    state.session.brush.projection = state.tool == Tool::Projection;
                    if let Some(name) = state.session.ensure_paint_layer() {
                        state.gpu_dirty = true;
                        state.set_status(format!("Painting on a new paint layer, \"{name}\" (the selected layer was not a paint layer)"), now);
                    }
                    // Painter warns when the stroke starts on another texture set's part.
                    if let Some(hit) = state.session.pick(&camera, sp)
                        && hit.material_slot != state.session.selected_texture_set().material_slot
                        && let Some(name) = state.session.document().texture_set_for_slot(hit.material_slot).map(|t| t.name.clone())
                    {
                        state.set_status(crate::keys::native_string(format!("This part belongs to texture set \"{name}\": Ctrl+Alt+right-click it to paint there")), now);
                    }
                    // A held: continue the previous stroke (stroke opacity keeps its cap).
                    state.session.set_continue_stroke(ui.input(|i| i.key_down(egui::Key::A)));
                    match state.session.begin_stroke() {
                        Ok(()) => {
                            state.painting = true;
                            state.session.set_stroke_pressure(stroke_pressure);
                            state.session.set_stroke_pen_pose(crate::tablet::pen_pose());
                            let line_from = if mods.shift { state.line_start(&camera) } else { None };
                            // Ctrl+Shift+click: the line snaps to 5 degree steps, as in Painter, and
                            // the next line starts where this one ended (not at the raw click).
                            let end = line_from.map_or(sp, |from| straight_line_end(from, sp, mods.command || mods.ctrl));
                            if let Some(from) = line_from {
                                let _ = state.session.stroke_to(&camera, from, true);
                                let _ = state.session.stroke_to(&camera, end, true);
                            } else {
                                let _ = state.session.stroke_to(&camera, sp, false);
                            }
                            state.set_line_start(end, &camera);
                        }
                        Err(subcraft_paint::PaintError::NoCloneSource) => state.set_status(crate::keys::native("Ctrl+click the model to set the clone source first"), now),
                        Err(e) => state.set_status(format!("Can't paint here: {e} (select a paint layer)"), now),
                    }
                }
            }
        }
    } else if state.painting && primary_down {
        if let Some(p) = pointer
            && delta != egui::Vec2::ZERO
        {
            let sp = to_screen(p);
            state.session.set_stroke_pressure(stroke_pressure);
            state.session.set_stroke_pen_pose(crate::tablet::pen_pose());
            // Every pointer position of this frame, not just the last: a pen reports several
            // hundred per second, and stamping along all of them follows a fast curve instead
            // of cutting it into one chord per frame (at no extra stamping cost).
            let mut path: Vec<Vec2> = ui.input(|i| i.events.iter().filter_map(|e| if let egui::Event::PointerMoved(q) = e { Some(to_screen(*q)) } else { None }).collect());
            if path.last() != Some(&sp) { path.push(sp); }
            let _ = state.session.stroke_to_many(&camera, &path);
            state.set_line_start(sp, &camera);
        }
    } else if state.painting && !primary_down {
        state.session.end_stroke();
        state.painting = false;
    }

    // ----- polygon fill: a click fills the element under the cursor, a drag every element in the box -----
    let fill_rect = state.fill_box.zip(pointer).map(|(a, b)| Rect::from_two_pos(a, b));
    if state.fill_box.is_some() && (state.tool != Tool::PolygonFill || bake_mode || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        state.fill_box = None;
    } else if let Some(start) = state.fill_box
        && !primary_down
    {
        state.fill_box = None;
        let end = pointer.unwrap_or(start);
        state.session.brush.mode = StrokeMode::Paint;
        // Shift+A held: a polygon loop for this fill (Painter's temporary Polygon loop mode).
        let temporary_loop = ui.input(|i| i.modifiers.shift && i.key_down(egui::Key::A));
        let looped = state.fill_selection.is_loop() || temporary_loop;
        let result = if looped {
            // Alt held at release mirrors a partial loop on the other side of the first click.
            let both_sides = ui.input(|i| i.modifiers.alt);
            let partial = state.fill_selection == subcraft_paint::PolygonSelectMode::PartialLoop && !temporary_loop;
            state.session.polygon_fill_loop(&camera, to_screen(start), to_screen(end), state.fill_mode, partial, both_sides)
        } else if crate::view_props::is_box_drag(start, end) {
            state.session.polygon_fill_box_hit(&camera, to_screen(start), to_screen(end), state.fill_mode, state.fill_visible_only, state.fill_hit_test)
        } else {
            state.session.polygon_fill(&camera, to_screen(start), state.fill_mode)
        };
        match result {
            Ok(tiles) if tiles.is_empty() && looped => state.set_status("Polygon fill: no polygon of this texture set under the cursor", now),
            Ok(tiles) if tiles.is_empty() && crate::view_props::is_box_drag(start, end) => state.set_status("Polygon fill: the box touched no triangle of this texture set", now),
            Ok(_) => {}
            Err(e) => state.set_status(format!("Polygon fill: {e}"), now),
        }
    }

    // ----- shape fill: the box dragged from the press is filled on release ---------------------
    let shape_box = state.shape_box.zip(pointer).map(|(a, b)| {
        let (min, max) = crate::shape_tool::drag_box(a.to_vec2(), b.to_vec2(), mods.shift, mods.command || mods.ctrl);
        Rect::from_min_max(min.to_pos2(), max.to_pos2())
    });
    if state.shape_box.is_some() && (state.tool != Tool::Shape || bake_mode || ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        state.shape_box = None;
    } else if state.shape_box.is_some() && !primary_down {
        state.shape_box = None;
        match shape_box.filter(|r| r.width() >= 2.0 && r.height() >= 2.0) {
            None => state.set_status("Shape fill: drag a box to draw the shape", now),
            Some(r) => {
                if let Some(name) = state.session.ensure_paint_layer() {
                    state.gpu_dirty = true;
                    state.set_status(format!("Painting on a new paint layer, \"{name}\" (the selected layer was not a paint layer)"), now);
                }
                if let Err(e) = state.session.fill_shape_projected(&camera, to_screen(r.min), to_screen(r.max), &state.shape) {
                    state.set_status(format!("Shape fill: {e}"), now);
                }
            }
        }
    }

    // ----- render --------------------------------------------------------------------------------
    state.sync_gpu();
    let painter = ui.painter_at(rect);
    let tracing = state.recovery.prefs.viewport.path_tracing && !bake_mode;
    let mut pt_error = None;
    let mut lut_error: Option<String> = None;
    let mask_view = crate::mask_view::active(state);
    // Geometry mask and Polygon Fill feedback on the model: left-out geometry greyed while the
    // mask is edited, the part or the fill element under the cursor tinted.
    let fill_hover = state.tool == Tool::PolygonFill && !bake_mode && !picking && !alt && !state.painting && state.fill_box.is_none() && response.hovered();
    let fill_triangle = if fill_hover {
        let slot = state.session.selected_texture_set().material_slot;
        pointer.and_then(|p| state.session.pick(&camera, to_screen(p))).filter(|hit| hit.material_slot == slot).map(|hit| hit.triangle)
    } else {
        None
    };
    let part_overlay = crate::part_overlay::update(state, parts_picking, hovered_part.filter(|_| response.hovered()), fill_triangle);
    match (&state.render_state, &mut state.renderer) {
        (Some(rs), Some(renderer)) => {
            let t0 = web_time::Instant::now();
            let mut params = state.camera.view_params(size);
            params.height_scale = state.height_scale;
            params.background = state.recovery.prefs.background_bottom;
            params.background_top = Some(state.recovery.prefs.background_top);
            let view = &state.recovery.prefs.viewport;
            params.antialias = view.antialias;
            params.oit = view.oit;
            params.exposure = view.exposure_value();
            params.post = view.post_params_at(state.session.scene().mesh.bounds.diagonal(), state.camera.eye_distance());
            // Colour profile: the HDR values divided by the white point and clamped (linear,
            // no tone curve), then shown raw or through the LUT by the renderer.
            params.color_profile = view.color_profile && !bake_mode;
            if params.color_profile {
                params.exposure *= view.white_point_scale();
                params.post.tone_map = subcraft_render::ToneMap::LinearSat;
            }
            // The profile's LUT: sent to the renderer when the choice (or the project) changes.
            let wanted = crate::color_lut::wanted(view, state.session.resources());
            if state.uploaded_color_lut != Some(wanted) {
                let result = match wanted.and_then(|id| state.session.resources().get(id)) {
                    Some(r) => {
                        let pixels = crate::color_lut::pixels(&r.bitmap);
                        renderer.set_color_lut(&rs.device, &rs.queue, Some((&pixels, r.bitmap.width, r.bitmap.height)))
                    }
                    None => renderer.set_color_lut(&rs.device, &rs.queue, None),
                };
                lut_error = result.err();
                state.uploaded_color_lut = Some(wanted);
            }
            params.view_mode = view.view_mode();
            params.solo_channel = view.solo.filter(|_| view.mesh_map.is_none());
            params.mask_view = mask_view;
            params.channel_display = view.channel_display();
            params.mip_bias = -(view.mip_bias.min(3) as f32);
            params.shadows = view.shadow_params();
            params.highlight_slot = state.highlight_slot.take();
            params.displacement = view.displacement_params(state.session.scene().mesh.triangle_count());
            renderer.set_texture_filtering(&rs.device, view.anisotropy.samples());
            // Uploads that change neither the view nor the document (symmetry guides, wireframe,
            // bake preview, environment): TAA restarts on them too (QA 2026-11: a finished average
            // kept the old guide lines after a mirror-plane move).
            let mut overlay_uploaded = false;
            if let Some(change) = &part_overlay {
                renderer.set_part_overlay(&rs.device, &rs.queue, change.as_ref().map(|(slot, texels)| (*slot, crate::part_overlay::SIZE, texels.as_slice())));
                overlay_uploaded = true;
            }
            let symmetry_display = view.symmetry_display;
            params.symmetry_guides = view.symmetry_guides && state.session.brush.options.has_symmetry() && !bake_mode
                && !(view.symmetry_cursor_hide_painting && state.painting);
            if params.symmetry_guides {
                let key = crate::symmetry_view::GuideKey::new(&state.session, &symmetry_display);
                if state.symmetry_uploaded != Some(key) {
                    renderer.set_symmetry_guides(&rs.device, &crate::symmetry_view::guide_lines(&state.session, &symmetry_display));
                    state.symmetry_uploaded = Some(key);
                    overlay_uploaded = true;
                }
            }
            // Polygon Fill shows the active texture set's polygons, as in Painter.
            let tool_slot = (state.tool == Tool::PolygonFill).then(|| state.session.selected_texture_set().material_slot);
            params.wireframe = crate::view_extras::wire_slot(view.wireframe, tool_slot).is_some() && !bake_mode;
            if params.wireframe {
                let before = state.wire_uploaded;
                crate::view_extras::sync_wireframe(renderer, &rs.device, view, &state.session.scene().mesh, &mut state.wire_uploaded, tool_slot);
                overlay_uploaded |= state.wire_uploaded != before;
            }
            if let Some(high) = &state.bake.preview_mesh {
                if !state.bake.preview_uploaded {
                    renderer.set_bake_preview(&rs.device, Some((&state.session.scene().mesh, high)));
                    state.bake.preview_uploaded = true;
                    state.bake.cage_normals_uploaded = None;
                    state.bake.miss_uploaded = false;
                    overlay_uploaded = true;
                }
            } else if !state.bake.preview_uploaded {
                renderer.set_bake_preview(&rs.device, None);
                state.bake.preview_uploaded = true;
            }
            // Seam check: found once per mesh, uploaded when the lines change.
            if state.bake.vis.show_seams {
                let mesh = &state.session.scene().mesh;
                let key = std::sync::Arc::as_ptr(mesh) as usize;
                if state.bake.seam_edges.as_ref().is_none_or(|(k, _)| *k != key) {
                    let edges = subcraft_bake::seam_check::hard_edges_without_seams(mesh).iter().map(|e| [e.a, e.b, e.normal]).collect();
                    state.bake.seam_edges = Some((key, edges));
                    state.bake.seams_uploaded = false;
                }
                if !state.bake.seams_uploaded && let Some((_, edges)) = &state.bake.seam_edges {
                    renderer.set_bake_seam_lines(&rs.device, edges);
                    state.bake.seams_uploaded = true;
                }
            }
            // The cage is drawn along the normals the bake's rays follow (issue #307).
            if let Some(averaged) = state.bake.cage_normals_due() {
                let low = &state.session.scene().mesh;
                let normals = averaged.then(|| subcraft_bake::averaged_normals(low));
                renderer.set_bake_cage_normals(&rs.device, low, normals.as_deref());
            }
            params.bake_overlay = state.bake.overlay_active();
            // Picking and the brush follow the displacement preview as it is drawn.
            let displaced = params.displacement.filter(|_| subcraft_render::caps::get().compute && !params.bake_overlay);
            state.session.set_displacement_preview(displaced.map(|level| (level, params.height_scale)));
            if state.bake.preview_mesh.is_some() && !state.bake.miss_uploaded && let Some(r) = &state.bake.cage_result {
                let maps: Vec<(u32, &subcraft_image::TiledImage)> = r.maps.iter().map(|(_, slot, img)| (*slot, img)).collect();
                renderer.set_bake_miss_maps(&rs.device, &rs.queue, &maps);
                state.bake.miss_uploaded = true;
                overlay_uploaded = true;
            }
            params.bake_miss_heatmap = state.bake.heatmap_shown();
            params.bake_cage = state.bake.cage;
            if let Some(high) = &state.bake.preview_mesh {
                let low = state.session.scene().mesh.bounds;
                params.bake_high_transform = state.session.settings().bake_placement.matrix((low.min, low.max), (high.bounds.min, high.bounds.max));
            }
            params.bake_high_opacity = state.bake.high_opacity;
            params.bake_vis = state.bake.vis;
            params.bake_vis.only_slot = state.bake.vis_selected_only.then(|| state.session.selected_texture_set().material_slot);
            // The neutral material only belongs to Baking mode.
            params.bake_vis.neutral_material &= bake_mode;
            params.bake_distances = [state.bake.settings.cage_front, state.bake.settings.cage_rear];
            // The mesh map viewer (View > Mesh maps, B): a baked map raw on the model.
            if !bake_mode { params.bake_map = state.recovery.prefs.viewport.mesh_map; }
            if state.bake.open && state.bake.live_maps && !params.bake_overlay {
                params.bake_map = state.bake.displayed_map.or(state.recovery.prefs.viewport.mesh_map);
            }
            params.grid = view.grid_params(state.session.scene().mesh.bounds);
            let render_size = view.render_size(size);
            let (env_rotation, env_intensity) = crate::panels::shelf::environment_view(&view.display, state.env.rotation_deg, state.camera.yaw);
            params.environment.background_opacity = view.env_opacity;
            params.environment.background_blur = view.env_blur;
            let env_before = state.env.uploaded;
            crate::panels::shelf::apply_environment(
                &state.library,
                state.env.index,
                env_rotation,
                env_intensity,
                &mut params,
                renderer,
                &mut state.env.uploaded,
                &rs.device,
                &rs.queue,
            );
            // Shift+MMB turns the key light around the model (on top of following the camera).
            if state.light_yaw != 0.0 || state.light_pitch != 0.0 {
                params.light_dir = lit_direction(params.light_dir, state.light_yaw, state.light_pitch);
            }
            // Rendering mode: path trace instead of rasterizing; any failure falls back to raster.
            let mut pt_settings = view.path_trace_settings(state.pt_paused);
            // The camera's depth of field (Aperture and Focus distance) as a real lens.
            pt_settings.depth_of_field = params.post.dof;
            pt_settings.focus = params.post.dof_focus;
            if !tracing && state.pt_active {
                renderer.release_path_tracer();
                state.pt_active = false;
                state.pt_status = None;
            }
            let mut traced = false;
            if tracing {
                let scene = state.session.scene();
                let key = std::sync::Arc::as_ptr(&scene.mesh) as usize as u64 ^ ((scene.mesh.triangle_count() as u64) << 40);
                let pt_scene = subcraft_render::PathTraceScene { mesh: &scene.mesh, bvh: &scene.bvh, key };
                // A resolution override keeps the vertical field of view and widens or narrows it.
                let trace_size = view.trace_size(size);
                let pt_params = trace_params(&params, render_size, trace_size);
                match renderer.render_path_traced(&rs.device, &rs.queue, trace_size, &pt_params, &pt_scene, &pt_settings) {
                    Ok((_, status)) => {
                        traced = true;
                        state.pt_active = true;
                        state.pt_status = Some(status);
                    }
                    Err(e) => pt_error = Some(e),
                }
            }
            if traced {
                state.taa = TaaState::default();
            } else {
                // Temporal anti-aliasing: number the frames of the average; once it has its
                // accumulations the finished image stays on screen until something changes.
                overlay_uploaded |= state.env.uploaded != env_before;
                // Anything else the renderer was handed since the last frame (material settings,
                // hidden sets, the colour LUT, filtering): with TAA off this is what decides
                // whether the scene is drawn again (issue #628).
                let generation = renderer.scene_generation();
                overlay_uploaded |= state.renderer_generation != generation;
                state.renderer_generation = generation;
                let scene = (state.session.revision(), state.gpu_changed || state.painting || overlay_uploaded);
                let accumulations = view.taa.then_some(view.taa_accumulations);
                let kept = renderer.target().is_some_and(|t| t.size == render_size);
                match taa_step(&mut state.taa, &params, accumulations, scene) {
                    None if kept => {}
                    step => {
                        params.taa_frame = step.unwrap_or(0);
                        if step.is_none() { state.taa = TaaState::default(); }
                        renderer.render(&rs.device, &rs.queue, render_size, &params);
                        if params.taa_frame > 0 { ui.ctx().request_repaint(); }
                    }
                }
            }
            let target = if traced { renderer.path_target() } else { renderer.target() }.expect("rendered above");
            let mut egui_renderer = rs.renderer.write();
            let id = match state.viewport_texture {
                Some(id) => {
                    egui_renderer.update_egui_texture_from_wgpu_texture(&rs.device, &target.display_view, wgpu::FilterMode::Linear, id);
                    id
                }
                None => {
                    let id = egui_renderer.register_native_texture(&rs.device, &target.display_view, wgpu::FilterMode::Linear);
                    state.viewport_texture = Some(id);
                    id
                }
            };
            state.frame_time_ms = t0.elapsed().as_secs_f32() * 1000.0;
            let full = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            if traced && view.pt_override {
                // The override has its own aspect: letterbox it inside the view.
                let [w, h] = view.trace_size(size);
                painter.rect_filled(rect, 0.0, Color32::BLACK);
                painter.image(id, camera_frame_rect(rect, w as f32 / h as f32), full, Color32::WHITE);
            } else {
                painter.image(id, rect, full, Color32::WHITE);
            }
        }
        _ => {
            painter.rect_filled(rect, 0.0, theme::BG_0());
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "No GPU renderer available", theme::font(15.0), theme::TEXT_FAINT());
        }
    }

    if let Some(e) = lut_error {
        state.set_status(format!("Color LUT: {e}"), now);
    }
    if let Some(e) = pt_error {
        log::warn!("{e}");
        state.recovery.prefs.viewport.path_tracing = false;
        state.pt_status = None;
        state.set_status(e, now);
    }

    // ----- overlays ------------------------------------------------------------------------------
    // Symmetry "Show Plane": each active mirror plane as a translucent sheet in its axis colour.
    if !bake_mode && state.recovery.prefs.viewport.symmetry_plane && state.tool != Tool::Pen {
        let (options, bounds) = (&state.session.brush.options, state.session.scene().mesh.bounds);
        for axis in (0..3).filter(|&a| options.symmetry[a]) {
            // At the plane's axis position (moved with the manipulator or the menu).
            let plane = options.mirror_plane(axis, bounds.center());
            let corners: Option<Vec<Pos2>> = mirror_plane_corners(&bounds, axis).iter()
                .map(|&q| { let mut q = q; q[axis] = plane; q })
                .map(|q| camera.project(q).map(|s| rect.min + egui::vec2(s.x / pixel_scale.x, s.y / pixel_scale.y)))
                .collect();
            if let Some(corners) = corners {
                let c = AXIS_COLORS[axis];
                painter.add(egui::Shape::convex_polygon(corners, c.gamma_multiply(0.12), Stroke::new(1.0, c.gamma_multiply(0.6))));
            }
        }
    }
    if !bake_mode {
        crate::paths_panel::show(state, ui, rect, now);
    }
    // Paths panel hover: that path drawn over the view.
    if state.tool == Tool::Pen && let Some(id) = crate::paths_panel::hovered(ui) && state.session.selection().layer != Some(id)
        && let Some(path) = crate::paths_panel::path_of(state, id) && let Ok(points) = path.polyline(0.002)
    {
        for pair in points.windows(2) {
            if let (Some(a), Some(b)) = (pen_position(state, &camera, rect, pair[0]), pen_position(state, &camera, rect, pair[1])) {
                painter.line_segment([a, b], Stroke::new(3.0, Color32::from_rgba_unmultiplied(255, 255, 255, 170)));
            }
        }
    }
    // Shift+P: dotted preview of the next segment, from the last point to the cursor.
    let preview_id = egui::Id::new("pen_segment_preview");
    let mut segment_preview = ui.data(|d| d.get_temp::<bool>(preview_id)).unwrap_or(true);
    if state.tool == Tool::Pen && response.hovered() && !typing && ui.input(|i| i.key_pressed(egui::Key::P) && i.modifiers.shift && !i.modifiers.ctrl && !i.modifiers.command) {
        segment_preview = !segment_preview;
        ui.data_mut(|d| d.insert_temp(preview_id, segment_preview));
    }
    if state.tool == Tool::Pen && segment_preview && !state.pen.is_editing() && let Some(cursor) = response.hover_pos()
        && let Some(last) = pen_last_point(state, &camera, rect)
    {
        let to = if mods.ctrl || mods.command { snap_angle(last, cursor, state.pen_snap.angle()) } else { cursor };
        painter.extend(egui::Shape::dashed_line(&[last, to], Stroke::new(1.2, Color32::from_white_alpha(190)), 5.0, 4.0));
    }
    // The texture set's other paths, in the unselected colour (Pen properties > Display).
    if state.tool == Tool::Pen && state.pen_display.show {
        let current = state.session.selection().layer;
        for (id, _, visible) in crate::paths_panel::path_layers(state) {
            if visible && Some(id) != current && let Some(path) = crate::paths_panel::path_of(state, id) {
                crate::pen::draw_unselected(&painter, &path, &state.pen_display, |uv| pen_position(state, &camera, rect, uv));
            }
        }
    }
    // Where a click would snap to (Pen properties > Snap).
    if state.tool == Tool::Pen && state.pen_snap.any() && !state.pen.is_editing() && let Some(cursor) = response.hover_pos() {
        let snapped = pen_snapped(state, &camera, rect, pixel_scale, cursor);
        if snapped != cursor {
            painter.circle_stroke(snapped, 5.0, Stroke::new(1.5, ACCENT()));
        }
    }
    if state.tool == Tool::Pen && let Some(path) = state.pen.preview(&state.session) {
        crate::pen::draw(&painter, path, &state.pen.selected_anchors(), &state.pen_display, |uv| pen_position(state, &camera, rect, uv));
    }
    if state.tool == Tool::Pen && let Some(start) = ui.data(|d| d.get_temp::<egui::Pos2>(pen_box_id())) && let Some(cursor) = response.hover_pos() {
        let area = egui::Rect::from_two_pos(start, cursor);
        painter.rect_filled(area, 0.0, ACCENT().gamma_multiply(0.12));
        painter.rect_stroke(area, 0.0, Stroke::new(1.0, ACCENT()), egui::StrokeKind::Inside);
    }
    if let Some(p) = response.hover_pos() {
        if paint_tool && !alt {
            if let Some(pick) = state.session.pick(&camera, to_screen(p)) {
                // Texture size space needs the set's texel density (cached per material slot).
                let density = if state.session.brush.settings.size_space == subcraft_paint::SizeSpace::Texture {
                    let (slot, mesh) = (pick.material_slot, &state.session.scene().mesh);
                    *state.uv_density.entry(slot).or_insert_with(|| subcraft_paint::stroke::uv_per_unit(mesh, slot))
                } else { 0.0 };
                let ppu = camera.pixels_per_unit(pick.depth);
                let r_px = state.session.brush_radius_in(ppu, size[1] as f32, density) * ppu / pixel_scale.y;
                let color = if state.tool == Tool::Eraser { Color32::from_rgb(120, 190, 255) } else { ACCENT() };
                let style = state.recovery.prefs.viewport.brush_cursor;
                let hardness = state.session.brush.settings.hardness;
                // Full preview: the tip itself (alpha shape, angle, roundness), cached as a texture.
                // A stroke here would be refused (a fill layer, a path...): say so at the cursor.
                let blocked = state.session.stroke_blocker(crate::brush_bar::stroke_mode(state.tool)).filter(|e| *e != subcraft_paint::PaintError::NoCloneSource);
                if let Some(reason) = blocked {
                    crate::brush_cursor::draw_blocked(&painter, p, r_px, &reason.to_string());
                } else {
                    let footprint = (style == crate::viewport_bar::BrushCursor::Full).then(|| crate::brush_cursor::footprint_texture(state, ui.ctx()));
                    brush_mark(&painter, p, r_px, hardness, color, style, true, footprint);
                }
                // Symmetry: a second cursor where each copy paints (faint when the copy's point
                // is hidden behind the model).
                let prefs = &state.recovery.prefs.viewport;
                if prefs.symmetry_cursor && !(prefs.symmetry_cursor_hide_painting && state.painting) {
                    let options = &state.session.brush.options;
                    let center = state.session.scene().mesh.bounds.center();
                    for (at, visible) in symmetry_cursors(&camera, options, center, pick.position, |s| state.session.pick(&camera, s).map(|h| h.depth)) {
                        let at = rect.min + egui::vec2(at.x / pixel_scale.x, at.y / pixel_scale.y);
                        let c = if visible { color.gamma_multiply(0.8) } else { color.gamma_multiply(0.3) };
                        brush_mark(&painter, at, r_px, hardness, c, style, false, None);
                    }
                }
            }
            // Lazy mouse: the grey ring the cursor moves in before the brush follows.
            let lazy = state.session.brush.options.lazy_distance_px;
            if lazy > 0.0 {
                painter.circle_stroke(p, lazy / pixel_scale.y, Stroke::new(1.0, Color32::from_gray(150)));
            }
            // Shift: dotted preview of the straight line from the last stroke point (snapped with
            // Ctrl, exactly where the click would draw it).
            if mods.shift && !state.painting && let Some(from) = state.line_start(&camera) {
                let to_pos = |s: Vec2| rect.min + egui::vec2(s.x / pixel_scale.x, s.y / pixel_scale.y);
                let end = straight_line_end(from, to_screen(p), mods.command || mods.ctrl);
                painter.extend(egui::Shape::dashed_line(&[to_pos(from), to_pos(end)], Stroke::new(1.2, Color32::from_white_alpha(200)), 5.0, 4.0));
            }
        } else if state.tool == Tool::PolygonFill && !picking {
            painter.circle_filled(p, 3.0, ACCENT());
        }
        ui.ctx().set_cursor_icon(if alt { egui::CursorIcon::Move } else { egui::CursorIcon::Crosshair });
    }
    if state.tool == Tool::Clone && let Some(source) = state.session.clone_source() && let Some(at) = camera.project(source) {
        let marker = rect.min + egui::vec2(at.x / pixel_scale.x, at.y / pixel_scale.y);
        let cross = Color32::from_rgb(120, 220, 255);
        for (w, c) in [(3.0, Color32::from_black_alpha(160)), (1.5, cross)] {
            painter.line_segment([marker - egui::vec2(7.0, 0.0), marker + egui::vec2(7.0, 0.0)], Stroke::new(w, c));
            painter.line_segment([marker - egui::vec2(0.0, 7.0), marker + egui::vec2(0.0, 7.0)], Stroke::new(w, c));
        }
        // While an aligned offset exists, the copy comes from beside the cursor: show it.
        if let (Some(offset), Some(p)) = (state.session.clone_offset(), response.hover_pos()) {
            let from = p + egui::vec2(offset.x / pixel_scale.x, offset.y / pixel_scale.y);
            painter.circle_stroke(from, 6.0, Stroke::new(1.5, cross));
        }
    }
    if state.fill_selection.is_loop() || ui.input(|i| i.modifiers.shift && i.key_down(egui::Key::A)) {
        // Loop modes: the drag is a direction, drawn as an arrow from the first click.
        if let (Some(a), Some(b)) = (state.fill_box, pointer) && crate::view_props::is_box_drag(a, b) {
            painter.arrow(a, b - a, Stroke::new(1.5, crate::theme::ACCENT()));
        }
    } else if let Some(r) = fill_rect.filter(|r| state.fill_box.is_some() && crate::view_props::is_box_drag(r.min, r.max)) {
        crate::view_props::draw_fill_box(&painter, r, state.fill_visible_only);
        // Painter's tooltip: what the box will fill, counted again when the box changes.
        let (a, b) = (to_screen(r.min), to_screen(r.max));
        let key = [a.x, a.y, b.x, b.y].map(|v| v.round() as i32);
        if state.fill_count.is_none_or(|(k, _)| k != key) {
            let counts = state.session.polygon_fill_box_count(&camera, a, b, state.fill_mode, state.fill_visible_only, state.fill_hit_test);
            state.fill_count = Some((key, counts));
        }
        if let Some((_, (elements, tris))) = state.fill_count {
            let text = crate::view_props::fill_count_label(elements, tris, state.fill_mode);
            pill(&painter, r.right_bottom() + egui::vec2(8.0, 8.0), egui::Align2::LEFT_TOP, &text, theme::OVERLAY_TEXT);
        }
    }
    if let (Some(a), Some(b)) = (state.parts_box, pointer) && crate::view_props::is_box_drag(a, b) {
        crate::view_props::draw_fill_box(&painter, Rect::from_two_pos(a, b), false);
    }
    if let Some(r) = shape_box.filter(|_| state.shape_box.is_some()) {
        let points = crate::shape_tool::outline(&state.shape, r.min.to_vec2(), r.max.to_vec2(), |v| v.to_pos2());
        crate::shape_tool::draw_preview(&painter, points, r);
    }
    crate::symmetry_view::overlay(state, ui, &painter, rect, pixel_scale, &camera, !bake_mode && state.tool != Tool::Pen);
    if !bake_mode {
        crate::warp_view::overlay(state, ui, &painter, rect, pixel_scale, &camera);
        crate::projection_gizmo::overlay(state, &painter, rect, pixel_scale, &camera);
    }
    draw_projection_preview(state, ui, &painter, rect);
    draw_stencil(state, ui, &painter, rect, size);
    visualization_overlays(state, &painter, rect, bake_mode);
    if env_hover {
        painter.rect_stroke(rect.shrink(2.0), 0.0, egui::Stroke::new(2.0, theme::ACCENT()), egui::StrokeKind::Inside);
        painter.text(rect.center_top() + egui::vec2(0.0, 28.0), egui::Align2::CENTER_CENTER, crate::i18n::tr("Use as the environment map"), theme::font(13.0), theme::ACCENT());
    }
    if let Some(item) = drop_hover {
        painter.rect_stroke(rect.shrink(1.0), 0.0, Stroke::new(2.0, ACCENT()), egui::StrokeKind::Inside);
        // The geometry that receives the drop: the part under the cursor with Ctrl (outlined),
        // otherwise its texture set (highlighted by the renderer).
        let part_drop = (mods.command || mods.ctrl) && !mods.alt && !matches!(item, crate::panels::shelf::ShelfDrag::Alpha(_) | crate::panels::shelf::ShelfDrag::SmartMask(_));
        if let Some(p) = pointer {
            if part_drop && let Some(target) = state.session.surface_target(&camera, to_screen(p), state.parts_kind) {
                for [a, b] in drop_outline(state, target.part, &camera, rect, pixel_scale) {
                    painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(140)));
                    painter.line_segment([a, b], Stroke::new(1.6, ACCENT()));
                }
            } else if let Some(hit) = state.session.pick(&camera, to_screen(p)) {
                state.highlight_slot = Some(hit.material_slot);
                ui.ctx().request_repaint();
            }
        }
        let target = state.session.selected_layer().map(|l| l.name.clone());
        let mut what = crate::panels::shelf::drop_label(item, mods.alt, target.as_deref().filter(|_| mods.alt), false);
        if (mods.command || mods.ctrl) && !mods.alt && !matches!(item, crate::panels::shelf::ShelfDrag::Alpha(_) | crate::panels::shelf::ShelfDrag::SmartMask(_)) {
            let id_map = pointer.and_then(|p| state.session.pick(&camera, to_screen(p)))
                .and_then(|pick| state.session.document().texture_set_for_slot(pick.material_slot).map(|ts| ts.id))
                .is_some_and(|ts| state.session.has_id_map(ts));
            what.push_str(if id_map { ", only on the ID colour under the cursor" } else { ", only on the part under the cursor" });
        }
        pill(&painter, rect.center_top() + egui::vec2(0.0, 14.0), egui::Align2::CENTER_TOP, &format!("Release to: {what}"), theme::OVERLAY_TEXT);
    }
    if crate::color_picker::pick_target(ui.ctx()).is_some() {
        let text = if state.recovery.prefs.picker_reads_screen { "Click anywhere in the window to take the colour shown there · Esc cancels" } else { "Click the model (its material's value) or anywhere else in the window (the colour shown) · Esc cancels" };
        pill(&painter, rect.center_top() + egui::vec2(0.0, 14.0), egui::Align2::CENTER_TOP, text, theme::OVERLAY_TEXT);
    }
    // Painter's mask view: say what is shown and how to get back; Esc goes back too.
    if let Some(text) = crate::mask_view::label(state) {
        pill(&painter, rect.center_top() + egui::vec2(0.0, 40.0), egui::Align2::CENTER_TOP, &text, theme::OVERLAY_TEXT);
        if response.hovered() && ui.input(|i| i.key_pressed(egui::Key::Escape)) { state.mask_view = None; }
    }
    let bake_hint = state.bake.displayed_map.map(|k| format!("Bake preview · {} · close Bake Mesh Maps to return to material", k.display_name()));
    let orbit = scheme.orbit_hint();
    let hint: String = if bake_mode {
        if state.bake.overlay_active() { format!("Blue: high poly · Red: exposed low poly · Pale: cage · {orbit} · Wheel zoom") }
        else { bake_hint.clone().unwrap_or_else(|| format!("Baking mesh maps · {orbit} · Wheel zoom")) }
    } else { String::new() };
    let mut hint_plate = None;
    if bake_mode {
        pill(&painter, rect.left_bottom() + egui::vec2(10.0, -10.0), egui::Align2::LEFT_BOTTOM, &hint, theme::OVERLAY_TEXT_FAINT);
    } else if state.recovery.prefs.viewport.hints {
        let c = crate::viewport_hints::HintContext {
            tool: state.tool,
            nav: scheme,
            keymap: state.recovery.prefs.keys(),
            ctrl: mods.command || mods.ctrl,
            shift: mods.shift,
            alt: mods.alt,
            tracing,
            hidden_parts: state.session.has_hidden_parts(),
            stencil: state.session.brush.stencil.is_some(),
            mask: state.session.brush.target.is_mask(),
            picking_parts: parts_picking,
            text_armed,
        };
        hint_plate = crate::viewport_hints::draw(&painter, rect, &crate::viewport_hints::cached(ui.ctx(), c));
    }
    // The grid's unit, bottom left while the grid is on: just above the hints when they show.
    let grid_on = state.recovery.prefs.viewport.grid;
    if !bake_mode && grid_on && let Some(step) = subcraft_render::grid_step(state.session.scene().mesh.bounds) {
        pill(&painter, grid_readout_anchor(rect, hint_plate), egui::Align2::LEFT_BOTTOM, &grid_unit_label(step), theme::OVERLAY_TEXT_FAINT);
    }
    let mut right = rect.right_top() + egui::vec2(-10.0, 10.0);
    // A stencil masks every stroke until it is cleared: say so, with Clear (and Reset while S is held).
    if !bake_mode && let Some(r) = stencil_badge(state, ui, right, stencil_edit, now) {
        right.x = r.left() - 6.0;
    }
    if state.tool != Tool::Pen && state.session.brush.options.has_symmetry() {
        let options = &state.session.brush.options;
        let mut axes: String = ["X", "Y", "Z"].iter().zip(options.symmetry).filter(|(_, on)| *on).map(|(a, _)| *a).collect();
        let n = options.radial.effective_count(options.symmetry.iter().filter(|&&m| m).count());
        if n > 1 {
            if !axes.is_empty() { axes.push_str(" + "); }
            axes.push_str(&format!("Radial {}×{n}", ["X", "Y", "Z"][(options.radial.axis as usize).min(2)]));
        }
        let r = pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Symmetry {axes}", icons::SYMMETRY), ACCENT());
        right.x = r.left() - 6.0;
    }
    if let Some(q) = state.session.quick_mask() {
        let text = if q.editing { "Quick mask · editing · U apply · Y clear" } else { "Quick mask on · U edit · I invert · Y clear" };
        let r = pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  {text}", icons::SELECTION), ACCENT());
        right.x = r.left() - 6.0;
    }
    if state.session.hide_excluded() {
        let r = pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Excluded geometry hidden · Alt+H", icons::EYE_SLASH), ACCENT());
        right.x = r.left() - 6.0;
    }
    if tracing && let Some(s) = state.pt_status {
        let progress = if s.max_samples > 0 { format!("{} / {} samples", s.samples, s.max_samples) } else { format!("{} samples", s.samples) };
        let what = if state.pt_paused { "paused".to_string() } else if s.converged() { "done".to_string() } else { format!("{:.0} samples/s", s.samples_per_second) };
        let r = pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Rendering · {progress} · {what}  ·  F10 exit", icons::SUN), ACCENT());
        right.x = r.left() - 6.0;
        if !state.pt_paused && !s.converged() {
            ui.ctx().request_repaint();
        }
    }
    if picking {
        let shown = state.session.selected_layer().and_then(|l| l.parts.as_ref()).filter(|p| p.enabled).map(|p| p.parts.contains(&hovered_part.unwrap_or(u32::MAX)));
        let what = match (hovered_part, shown) {
            (Some(_), Some(true)) => "click to hide the layer on this part",
            (Some(_), _) => "click to show the layer on this part",
            (None, _) => "click parts to show / hide the layer",
        };
        let r = pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Picking parts: {what}  ·  Esc done", icons::CURSOR), ACCENT());
        right.x = r.left() - 6.0;
    }
    match state.session.brush.target {
        subcraft_paint::PaintTarget::MaskBase => { pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Painting mask", icons::MASK), ACCENT()); }
        subcraft_paint::PaintTarget::MaskEffect(_) => { pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Painting mask Paint effect", icons::MASK), ACCENT()); }
        subcraft_paint::PaintTarget::ContentEffect(_) => { pill(&painter, right, egui::Align2::RIGHT_TOP, &format!("{}  Painting Paint effect", icons::PAINT_BRUSH), ACCENT()); }
        subcraft_paint::PaintTarget::Content => {}
    }
    brush_notice(state, ui, &painter, rect, now);
    // Painter's engine progress bar: a thin moving bar at the top while layers are computed for
    // a while (not for the updates every brush dab causes); paused (Shift+Esc), a notice instead
    // and nothing moves.
    if state.session.engine_paused() {
        state.computing_since = None;
        pill(&painter, rect.center_top() + egui::vec2(0.0, 44.0), egui::Align2::CENTER_TOP, crate::i18n::tr("Computation paused · Shift+Esc to resume"), ACCENT());
    } else {
        let pending = state.session.composites_pending();
        let stroke = state.painting || state.uv.painting;
        if computing_bar_visible(&mut state.computing_since, pending, stroke, now) {
            computing_bar(&painter, rect, now);
        }
        if pending {
            ui.ctx().request_repaint_after(crate::app::PENDING_POLL);
        }
    }
    rendering_toggle(state, ui, rect, bake_mode);
    // Texture set highlight under the cursor while Ctrl+Alt (texture set selection) is held, not
    // while painting or navigating.
    if !bake_mode && (mods.ctrl || mods.command) && mods.alt && !state.painting && state.nav_drag.is_none()
        && let Some(p) = response.hover_pos()
        && let Some(hit) = state.session.pick(&state.camera.paint_camera(size), to_screen(p))
    {
        state.highlight_slot = Some(hit.material_slot);
        ui.ctx().request_repaint();
    }
    display_corner(state, ui, rect, bake_mode);
    camera_corner(state, ui, rect, bake_mode);
    if state.painting || response.dragged() {
        ui.ctx().request_repaint();
    }
}

/// Rendering mode (path tracing) toggle in the 3D view's bottom-right corner (F10 and the View
/// menu do the same); right-click for its settings, Pause while it is on.
/// Finger gestures on the 3D view ([`crate::touch`]): a lone finger orbits like the orbit drag
/// (about the point under it when orbiting around the cursor), two fingers pan, pinch to zoom and
/// twist to turn, three fingers pan.
fn touch_camera(state: &mut UiState, t: crate::touch::TouchMotion, rect: Rect, size: [u32; 2], pixel_scale: Vec2) {
    let free = state.recovery.prefs.viewport.free_rotation;
    if let Some(p) = t.began {
        state.nav_drag = None;
        state.orbit_free = None;
        let at = Vec2::new((p.x - rect.min.x) * pixel_scale.x, (p.y - rect.min.y) * pixel_scale.y);
        if state.recovery.prefs.orbit_around_cursor && let Some(hit) = state.session.pick(&state.camera.paint_camera(size), at) {
            state.orbit_pivot = Some(hit.position);
        }
    }
    let pivot = state.orbit_pivot.filter(|_| state.recovery.prefs.orbit_around_cursor).unwrap_or(state.camera.target);
    if t.one != egui::Vec2::ZERO {
        let turn = state.recovery.prefs.camera_speed.orbit(Vec2::new(t.one.x, t.one.y));
        if free { state.camera.free_orbit_around(pivot, turn.x, turn.y) } else { state.camera.orbit_around(pivot, turn.x, turn.y) }
    }
    if t.multi != egui::Vec2::ZERO {
        state.camera.pan(t.multi.x * pixel_scale.x, t.multi.y * pixel_scale.y, size[1] as f32);
    }
    // Fingers spreading apart bring the model closer.
    if t.zoom.is_finite() && t.zoom > 0.0 && t.zoom != 1.0 {
        state.camera.zoom(1.0 / t.zoom);
    }
    if t.twist != 0.0 {
        state.camera.twist(pivot, t.twist, free);
    }
}

fn rendering_toggle(state: &mut UiState, ui: &Ui, rect: Rect, bake_mode: bool) {
    if bake_mode {
        return;
    }
    egui::Area::new(ui.id().with("rendering_toggle"))
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(rect.right_bottom() + egui::vec2(-10.0, -10.0))
        .constrain_to(rect)
        .show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                let prefs = &mut state.recovery.prefs.viewport;
                if prefs.path_tracing {
                    let label = if state.pt_paused { "Resume" } else { "Pause" };
                    let tip = if state.pt_paused { "Resume sampling" } else { "Pause sampling (keeps the current image)" };
                    if ui.button(label).on_hover_text(tip).clicked() {
                        state.pt_paused = !state.pt_paused;
                    }
                }
                let response = ui.selectable_label(prefs.path_tracing, format!("{}  Render", icons::SUN))
                    .on_hover_text("Rendering mode (F10) · path-traced preview: real shadows, reflections and bounce light. Samples add up while the camera is still. Right-click for settings");
                if response.clicked() {
                    prefs.path_tracing = !prefs.path_tracing;
                }
                egui::Popup::context_menu(&response)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| crate::viewport_bar::rendering_settings(ui, prefs));
            });
        });
}

/// Painter's camera dropdown in the 3D view's top-right corner, only when the project has
/// imported cameras: Default camera or one of them, with a lock beside it.
/// Height taken by the display-mode dropdown at the 3D view's top right (the camera dropdown
/// sits below it).
const DISPLAY_CORNER_HEIGHT: f32 = 32.0;

/// Painter's display-mode dropdown at the 3D view's top right: material, each channel of the
/// selected texture set, the baked-normal views and the mesh maps.
fn display_corner(state: &mut UiState, ui: &Ui, rect: Rect, bake_mode: bool) {
    if bake_mode {
        return;
    }
    let channels: Vec<_> = state.session.selected_texture_set().channel_kinds().collect();
    let extra = state.session.extra_id_maps(state.session.selection().texture_set);
    egui::Area::new(ui.id().with("display_corner"))
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(rect.right_top() + egui::vec2(-10.0, 40.0))
        .constrain_to(rect)
        .show(ui.ctx(), |ui| {
            {
            let mask = crate::mask_view::dropdown_state(state);
            let request = ui.horizontal(|ui| {
                let request = crate::viewport_bar::view_mode(ui, &mut state.recovery.prefs.viewport, &channels, true, mask, &extra);
                crate::color_lut::top_bar_toggle(ui, &mut state.recovery.prefs.viewport, state.session.resources());
                request
            }).inner;
            if let Some(show) = request { crate::mask_view::apply_dropdown(state, show); }
        }
        });
}

fn camera_corner(state: &mut UiState, ui: &Ui, rect: Rect, bake_mode: bool) {
    if bake_mode || state.session.scene_cameras().is_empty() {
        return;
    }
    egui::Area::new(ui.id().with("camera_corner"))
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(rect.right_top() + egui::vec2(-10.0, 40.0 + DISPLAY_CORNER_HEIGHT))
        .constrain_to(rect)
        .show(ui.ctx(), |ui| {
            ui.horizontal(|ui| {
                crate::view_extras::camera_dropdown(ui, state, "viewport_camera");
                if state.active_camera.is_some() {
                    ui.checkbox(&mut state.camera_locked, crate::i18n::tr("Lock")).on_hover_text(crate::i18n::tr("Lock the camera: navigation leaves it where it is"));
                }
            });
        });
}

/// "Brush: name" with its tip thumbnail, anchored inside the 3D view's top-left corner (below
/// the viewport toolbar). Paint-only: it never takes pointer input. Holds, then fades out.
fn brush_notice(state: &mut UiState, ui: &Ui, painter: &egui::Painter, rect: Rect, now: f64) {
    let Some(notice) = &state.brush_notice else { return };
    let Some(opacity) = notice.opacity(now) else { state.brush_notice = None; return };
    let fade = |c: Color32| c.gamma_multiply(opacity);
    let galley = painter.layout_no_wrap(format!("Brush: {}", notice.name), theme::font(12.0), fade(theme::OVERLAY_TEXT));
    let thumb = crate::panels::shelf::tip_thumbnail(state, &notice.tip);
    let side = 22.0;
    let inset = if thumb.is_some() { side + 8.0 } else { 0.0 };
    let size = egui::vec2(galley.size().x + inset + 18.0, side.max(galley.size().y) + 10.0);
    let plate = Rect::from_min_size(rect.left_top() + egui::vec2(10.0, 10.0), size);
    painter.rect_filled(plate, 2.0, Color32::from_black_alpha((150.0 * opacity) as u8));
    painter.rect_filled(Rect::from_min_size(plate.min, egui::vec2(2.0, plate.height())), 0.0, fade(ACCENT()));
    if let Some(texture) = thumb {
        let image = Rect::from_min_size(plate.min + egui::vec2(9.0, (plate.height() - side) / 2.0), egui::vec2(side, side));
        painter.image(texture, image, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), fade(Color32::WHITE));
    }
    painter.galley(plate.min + egui::vec2(9.0 + inset, (plate.height() - galley.size().y) / 2.0), galley, fade(theme::OVERLAY_TEXT));
    ui.ctx().request_repaint();
}

/// Project UV controls only where their sampled surface is visible.
/// Where the path's last point is on screen while points are being added (it is selected).
/// `p` snapped to the vertices / edges / edge centres of the triangle under it, as the Pen
/// properties' Snap asks; `p` itself when snapping is off or nothing is close.
fn pen_snapped(state: &UiState, camera: &subcraft_app::Camera, rect: Rect, pixel_scale: Vec2, p: Pos2) -> Pos2 {
    let snap = state.pen_snap;
    if !snap.any() {
        return p;
    }
    let screen = Vec2::new((p.x - rect.min.x) * pixel_scale.x, (p.y - rect.min.y) * pixel_scale.y);
    let Some(pick) = state.session.pick(camera, screen) else { return p };
    let mesh = &state.session.scene().mesh;
    let Some(indices) = mesh.indices.get(pick.triangle as usize * 3..pick.triangle as usize * 3 + 3) else { return p };
    let corner = |i: u32| mesh.positions.get(i as usize).and_then(|&v| camera.project(v)).map(|s| rect.min + egui::vec2(s.x / pixel_scale.x, s.y / pixel_scale.y));
    let (Some(a), Some(b), Some(c)) = (corner(indices[0]), corner(indices[1]), corner(indices[2])) else { return p };
    crate::pen::snap_to_triangle(p, [a, b, c], snap).unwrap_or(p)
}

fn pen_last_point(state: &UiState, camera: &subcraft_app::Camera, rect: Rect) -> Option<Pos2> {
    let path = state.pen.preview(&state.session)?;
    let last = path.anchors.last()?;
    if path.is_closed() || state.pen.selected_anchor() != Some(last.id) { return None; }
    pen_position(state, camera, rect, last.position)
}

/// `to` moved onto the nearest direction from `from` that is a multiple of `step` radians
/// (same distance).
pub fn snap_angle(from: Pos2, to: Pos2, step: f32) -> Pos2 {
    let d = to - from;
    let len = d.length();
    if len < 1e-3 || step <= 0.0 { return to; }
    let angle = (d.y.atan2(d.x) / step).round() * step;
    from + egui::vec2(angle.cos(), angle.sin()) * len
}

/// Where a Pen tool rectangle selection started (screen), while it is dragged.
fn pen_box_id() -> egui::Id {
    egui::Id::new("pen_box_select")
}

fn pen_position(state: &UiState, camera: &subcraft_app::Camera, rect: Rect, uv: Vec2) -> Option<Pos2> {
    let position = state.session.pen_uv_position(uv)?;
    let screen = camera.project(position)?.truncate();
    let pick = state.session.pick(camera, screen)?;
    // Keep overlays off occluded/hidden surfaces. UV sampling is quantized to texel centers.
    let tolerance = state.session.scene().mesh.bounds.diagonal() * 0.03;
    if pick.material_slot != state.session.selected_texture_set().material_slot || pick.position.distance(position) > tolerance { return None; }
    Some(rect.min + egui::vec2(screen.x * rect.width() / camera.viewport[0] as f32, screen.y * rect.height() / camera.viewport[1] as f32))
}

/// The key light direction `base` turned `yaw` radians around the vertical and tilted `pitch`
/// radians up (negative: down, below the horizon lights the model from underneath).
pub fn lit_direction(base: glam::Vec3, yaw: f32, pitch: f32) -> glam::Vec3 {
    let turned = glam::Quat::from_rotation_y(yaw) * base.normalize_or(glam::Vec3::Y);
    let flat = glam::Vec2::new(turned.x, turned.z);
    let flat = if flat.length() > 1e-5 { flat.normalize() } else { glam::Vec2::new(1.0, 0.0) };
    let limit = std::f32::consts::FRAC_PI_2 - 0.02;
    let elevation = (turned.y.clamp(-1.0, 1.0).asin() + pitch).clamp(-limit, limit);
    glam::Vec3::new(flat.x * elevation.cos(), elevation.sin(), flat.y * elevation.cos())
}

/// Position (0..1) of the moving segment of the progress bar at time `now` (seconds).
pub fn computing_phase(now: f64) -> f32 {
    (now * 0.8).rem_euclid(1.0) as f32
}

/// Seconds layer computation has to keep running, outside a stroke, before the progress bar
/// shows: the short recomputes after each dab or edit don't flash it.
pub const COMPUTING_BAR_DELAY: f64 = 0.5;

/// Whether the 3D view shows its progress bar this frame. `since` remembers when the current
/// stretch of computation began; a stroke in progress restarts it, so painting never shows the
/// bar (issue #82) and a heavy recompute after the stroke shows it once it outlasts the delay.
pub fn computing_bar_visible(since: &mut Option<f64>, pending: bool, painting: bool, now: f64) -> bool {
    if !pending || painting {
        *since = None;
        return false;
    }
    now - *since.get_or_insert(now) >= COMPUTING_BAR_DELAY
}

fn computing_bar(painter: &egui::Painter, rect: Rect, now: f64) {
    let track = Rect::from_min_size(rect.left_top(), egui::vec2(rect.width(), 2.0));
    painter.rect_filled(track, 0.0, Color32::from_white_alpha(18));
    let width = rect.width() * 0.25;
    let x = rect.left() - width + (rect.width() + width) * computing_phase(now);
    let seg = Rect::from_min_max(egui::pos2(x.max(rect.left()), track.top()), egui::pos2((x + width).min(rect.right()), track.bottom()));
    if seg.width() > 0.0 {
        painter.rect_filled(seg, 0.0, ACCENT());
    }
}

#[cfg(test)]
mod light_tests {
    use super::{computing_bar_visible, computing_phase, lit_direction, COMPUTING_BAR_DELAY};
    use glam::Vec3;

    #[test]
    fn the_key_light_turns_tilts_and_reaches_under_the_model() {
        let base = Vec3::new(0.65, 0.75, 0.35).normalize();
        assert!((lit_direction(base, 0.0, 0.0) - base).length() < 1e-5, "no turn, no tilt: unchanged");
        let turned = lit_direction(base, std::f32::consts::FRAC_PI_2, 0.0);
        assert!((turned.y - base.y).abs() < 1e-5 && (turned.length() - 1.0).abs() < 1e-5, "turning keeps the height");
        let under = lit_direction(base, 0.0, -2.0);
        assert!(under.y < -0.5, "tilted down past the horizon the light comes from underneath: {under:?}");
        let top = lit_direction(base, 0.0, 10.0);
        assert!(top.y > 0.99 && top.y < 1.0, "the tilt stops just short of straight up (the direction stays defined): {top:?}");
        let straight_up = lit_direction(Vec3::Y, 1.0, -0.5);
        assert!(straight_up.is_finite() && straight_up.y < 1.0);
    }

    #[test]
    fn the_progress_segment_sweeps_and_wraps() {
        assert_eq!(computing_phase(0.0), 0.0);
        assert!((computing_phase(0.5) - 0.4).abs() < 1e-6);
        assert!(computing_phase(1.25) < 0.05, "wraps back to the start");
    }

    #[test]
    fn the_progress_bar_waits_and_never_shows_while_painting() {
        let mut since = None;
        assert!(!computing_bar_visible(&mut since, false, false, 0.0), "nothing to compute");
        // A stroke keeps the layers recomputing for its whole length: no bar.
        for i in 0..100 {
            assert!(!computing_bar_visible(&mut since, true, true, i as f64 * 0.1));
        }
        // After the stroke, a short recompute stays hidden...
        assert!(!computing_bar_visible(&mut since, true, false, 10.0));
        assert!(!computing_bar_visible(&mut since, true, false, 10.0 + COMPUTING_BAR_DELAY * 0.5));
        assert!(!computing_bar_visible(&mut since, false, false, 10.4));
        // ...a long one shows once it outlasts the delay.
        assert!(!computing_bar_visible(&mut since, true, false, 20.0));
        assert!(computing_bar_visible(&mut since, true, false, 20.0 + COMPUTING_BAR_DELAY));
        assert!(computing_bar_visible(&mut since, true, false, 25.0));
        // A new stroke hides it again.
        assert!(!computing_bar_visible(&mut since, true, true, 25.1));
        assert!(!computing_bar_visible(&mut since, true, false, 25.2), "the delay starts over");
    }
}

/// Rotation of a stencil being dragged: the free angle, or its nearest quarter turn with Shift.
pub fn stencil_drag_rotation(free: f32, snap: bool) -> f32 {
    if snap { subcraft_paint::snap_rotation(free) } else { free }
}

/// Put the stencil back where a newly loaded one sits (image and tiling kept).
pub fn reset_stencil(state: &mut UiState) {
    if let Some(st) = state.session.brush.stencil.clone() {
        let mut st = (*st).clone();
        st.reset_transform();
        state.session.brush.stencil = Some(std::sync::Arc::new(st));
    }
}

/// Take the stencil off the brush (Clear stencil): strokes paint everywhere again.
pub fn clear_stencil(state: &mut UiState, now: f64) {
    if state.session.brush.stencil.take().is_some() {
        state.session.brush.stencil_bypass = false;
        state.set_status(crate::i18n::tr("Stencil removed: the brush paints everywhere again"), now);
    }
}

/// Badge at the top right of the 3D and 2D views while a stencil masks the brush: "Stencil on"
/// with a Clear stencil button, and Reset stencil while S is held (`editing`). The stencil stays
/// on the brush across tools and strokes, so it must never be on without a visible way to take
/// it off. `right_top` is the badge's top-right corner; returns the rect it covers.
pub(crate) fn stencil_badge(state: &mut UiState, ui: &mut Ui, right_top: Pos2, editing: bool, now: f64) -> Option<Rect> {
    use crate::i18n::tr;
    let transformed = state.session.brush.stencil.as_ref()?.is_transformed();
    let max = Rect::from_min_max(egui::pos2(right_top.x - 640.0, right_top.y), egui::pos2(right_top.x, right_top.y + 26.0));
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(max).layout(egui::Layout::right_to_left(egui::Align::Center)));
    row.spacing_mut().item_spacing.x = 4.0;
    if row.button(format!("{}  {}", icons::X, tr("Clear stencil")))
        .on_hover_text(tr("Take the stencil off the brush so it paints everywhere again"))
        .clicked()
    {
        clear_stencil(state, now);
    }
    if editing && row.add_enabled(transformed, egui::Button::new(format!("{}  {}", icons::UNDO, tr("Reset stencil"))))
        .on_hover_text(tr("Stencil back to the center, upright, at its default size"))
        .clicked()
    {
        reset_stencil(state);
    }
    egui::Frame::new().fill(Color32::from_black_alpha(150)).inner_margin(egui::Margin::symmetric(8, 5)).show(&mut row, |ui| {
        ui.add(egui::Label::new(egui::RichText::new(format!("{}  {}", icons::IMAGE, tr("Stencil on"))).font(theme::font(11.5)).color(ACCENT())).selectable(false))
            .on_hover_text(tr("Paint goes only through the white of the stencil. Hold S and drag to place it, hold N to paint without it"));
    });
    Some(row.min_rect())
}

/// Alpha (0..=255) of the stencil overlay: its display opacity, or 0 while it is hidden.
pub fn stencil_overlay_alpha(display: crate::state::StencilDisplay, painting: bool, bypass: bool) -> u8 {
    if bypass || (painting && display.hide_when_painting) {
        return 0;
    }
    (display.opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// View parameters for tracing at `trace` pixels when the view renders at `view` pixels: the
/// projection keeps its vertical extent and takes the trace's aspect.
pub fn trace_params(params: &subcraft_render::ViewParams, view: [u32; 2], trace: [u32; 2]) -> subcraft_render::ViewParams {
    let aspect = |s: [u32; 2]| s[0].max(1) as f32 / s[1].max(1) as f32;
    let mut p = *params;
    let k = aspect(view) / aspect(trace);
    if (k - 1.0).abs() > 1e-6 && k.is_finite() {
        p.proj = glam::Mat4::from_scale(glam::Vec3::new(k, 1.0, 1.0)) * p.proj;
    }
    p
}

#[cfg(test)]
mod trace_params_tests {
    use super::trace_params;
    use glam::{Mat4, Vec3};

    #[test]
    fn a_wider_override_keeps_the_vertical_view_and_shows_more_to_the_sides() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(40f32.to_radians(), 800.0 / 600.0, 0.1, 100.0);
        let params = subcraft_render::ViewParams::new(view, proj);
        // Same aspect: unchanged.
        assert_eq!(trace_params(&params, [800, 600], [1600, 1200]).proj, proj);
        // 16:9 from 4:3: the projection is exactly the 16:9 one with the same vertical angle.
        let wide = trace_params(&params, [800, 600], [1920, 1080]);
        let want = Mat4::perspective_rh(40f32.to_radians(), 1920.0 / 1080.0, 0.1, 100.0);
        assert!(wide.proj.abs_diff_eq(want, 1e-5), "{:?} vs {want:?}", wide.proj);
        assert_eq!(wide.view, params.view, "only the projection changes");
        // A point at the view's top edge stays at the top edge.
        let top = Vec3::new(0.0, 5.0 * (20f32.to_radians()).tan(), 0.0);
        assert!(((wide.proj * wide.view).project_point3(top).y - 1.0).abs() < 1e-4);
    }
}

/// The largest picture of aspect `ratio` (width / height) that fits `view`, centred: the camera
/// frame. A ratio that is not a positive number gives the whole view.
pub fn camera_frame_rect(view: Rect, ratio: f32) -> Rect {
    if !(ratio.is_finite() && ratio > 0.0) || view.width() <= 0.0 || view.height() <= 0.0 {
        return view;
    }
    let size = if view.width() / view.height() > ratio { egui::vec2(view.height() * ratio, view.height()) } else { egui::vec2(view.width(), view.width() / ratio) };
    Rect::from_center_size(view.center(), size)
}

/// Display Settings overlays: the camera frame with its gate mask, the grid unit and the name
/// of the color component shown.
fn visualization_overlays(state: &UiState, painter: &egui::Painter, rect: Rect, bake_mode: bool) {
    let prefs = &state.recovery.prefs.viewport;
    if prefs.camera_frame {
        let frame = camera_frame_rect(rect, prefs.camera_frame_ratio);
        let mask = Color32::from_black_alpha((prefs.gate_opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
        // The four bars around the frame (two of them are empty, depending on the aspect).
        for bar in [
            Rect::from_min_max(rect.min, egui::pos2(rect.max.x, frame.min.y)),
            Rect::from_min_max(egui::pos2(rect.min.x, frame.max.y), rect.max),
            Rect::from_min_max(egui::pos2(rect.min.x, frame.min.y), egui::pos2(frame.min.x, frame.max.y)),
            Rect::from_min_max(egui::pos2(frame.max.x, frame.min.y), egui::pos2(rect.max.x, frame.max.y)),
        ] {
            if bar.width() > 0.5 && bar.height() > 0.5 {
                painter.rect_filled(bar, 0.0, mask);
            }
        }
        painter.rect_stroke(frame, 0.0, Stroke::new(1.0, Color32::from_white_alpha(170)), egui::StrokeKind::Inside);
    }
    if bake_mode {
        return;
    }
    if prefs.shown_channel().is_some() && let Some(name) = prefs.channel_component.overlay() {
        pill(painter, rect.left_top() + egui::vec2(10.0, 10.0), egui::Align2::LEFT_TOP, crate::i18n::tr(name), theme::OVERLAY_TEXT);
    }
    // The colour profile's name, top left, while it shapes the material view.
    if prefs.color_profile && prefs.shown_channel().is_none() && prefs.mesh_map.is_none() {
        let name = crate::color_lut::profile_name(prefs, state.session.resources());
        pill(painter, rect.left_top() + egui::vec2(10.0, 10.0), egui::Align2::LEFT_TOP, &name, theme::OVERLAY_TEXT);
    }
    // Axis indicator above the Render toggle in the bottom-right corner.
    if prefs.axis_indicator {
        let hover = painter.ctx().pointer_hover_pos().filter(|p| rect.contains(*p));
        let centre = axis_indicator_centre(rect);
        draw_axis_indicator(painter, centre, state.camera.view(), hover.and_then(|p| axis_indicator_hit(state.camera.view(), centre, p)));
    }
}

/// Bottom-left corner of the grid unit read-out: the view's corner, or just above the hints
/// plate when the hints show.
pub fn grid_readout_anchor(view: Rect, hints: Option<Rect>) -> Pos2 {
    match hints {
        Some(plate) => egui::pos2(view.left() + 10.0, plate.top() - 6.0),
        None => view.left_bottom() + egui::vec2(10.0, -10.0),
    }
}

/// End of a Shift+click straight line from `from` towards the cursor: Ctrl snaps it to 5 degree
/// steps, as in Painter. The stroke and its dotted preview both use it.
pub fn straight_line_end(from: Vec2, cursor: Vec2, snap: bool) -> Vec2 {
    if snap { crate::nav::snap_line_end(from, cursor, 5.0) } else { cursor }
}

/// The world X, Y and Z axes as seen through `view`: axis index, screen direction (y down, length
/// up to 1) and view depth, farthest first so nearer axes draw over it.
pub fn axis_indicator(view: glam::Mat4) -> [(usize, egui::Vec2, f32); 3] {
    let mut axes = [0, 1, 2].map(|i| {
        let d = view.transform_vector3([glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z][i]);
        (i, egui::vec2(d.x, -d.y), d.z)
    });
    // The view looks down -Z: the most negative depth is the farthest.
    axes.sort_by(|a, b| a.2.total_cmp(&b.2));
    axes
}

/// Red X, green Y, blue Z (axis indicator, mirror planes).
const AXIS_COLORS: [Color32; 3] = [Color32::from_rgb(232, 84, 84), Color32::from_rgb(116, 204, 92), Color32::from_rgb(86, 146, 240)];

/// Corners of the mirror plane of `axis` (0 = X) through the centre of `bounds`, in order around
/// it, reaching 10 % past the model each way (and never thinner than 5 % of its size, so a flat
/// model still shows a plane).
pub fn mirror_plane_corners(bounds: &subcraft_mesh::Aabb, axis: usize) -> [glam::Vec3; 4] {
    let c = bounds.center();
    let half = ((bounds.max - bounds.min) * 0.55).max(glam::Vec3::splat(bounds.diagonal() * 0.05));
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b): (f32, f32)| {
        let mut p = c;
        p[u] += a * half[u];
        p[v] += b * half[v];
        p
    })
}

/// The menu / status text of an axis view.
pub fn axis_view_name(view: crate::orbit::AxisView) -> &'static str {
    use crate::i18n::tr;
    use crate::orbit::AxisView as V;
    match view {
        V::Front => tr("Front view"),
        V::Back => tr("Back view"),
        V::Right => tr("Right view"),
        V::Left => tr("Left view"),
        V::Top => tr("Top view"),
        V::Bottom => tr("Bottom view"),
    }
}

/// Centre of the axis indicator: above the Render toggle in the bottom-right corner.
pub fn axis_indicator_centre(view: Rect) -> Pos2 {
    view.right_bottom() + egui::vec2(-44.0, -78.0)
}

/// Screen length of an indicator axis, and the click radius of its dots.
const AXIS_LENGTH: f32 = 22.0;
const AXIS_DOT: f32 = 7.0;
const AXIS_NEG_DOT: f32 = 5.0;

/// The indicator dot under `pos` (indicator centred at `centre`): the axis and whether it is the
/// dot of its negative end. Where dots overlap the one nearer the viewer wins, as drawn.
pub fn axis_indicator_hit(view: glam::Mat4, centre: Pos2, pos: Pos2) -> Option<(usize, bool)> {
    let mut best: Option<(f32, usize, bool)> = None;
    for (i, d, depth) in axis_indicator(view) {
        for (negative, tip, r, z) in [(false, centre + d * AXIS_LENGTH, AXIS_DOT + 1.5, depth), (true, centre - d * AXIS_LENGTH, AXIS_NEG_DOT + 1.5, -depth)] {
            if (pos - tip).length() <= r && best.is_none_or(|b| z > b.0) {
                best = Some((z, i, negative));
            }
        }
    }
    best.map(|(_, i, negative)| (i, negative))
}

/// Painter's orientation indicator: red X, green Y, blue Z from a common centre, with a small
/// ring at each axis' negative end (as Blender's gizmo). Every dot is a button (issue #740).
fn draw_axis_indicator(painter: &egui::Painter, centre: Pos2, view: glam::Mat4, hovered: Option<(usize, bool)>) {
    painter.circle_filled(centre, 32.0, Color32::from_black_alpha(60));
    let axes = axis_indicator(view);
    // Negative ends first: they sit behind the positive dots where they overlap.
    for (i, d, depth) in axes {
        let tip = centre - d * AXIS_LENGTH;
        let color = if depth > 0.05 { AXIS_COLORS[i].gamma_multiply(0.45) } else { AXIS_COLORS[i].gamma_multiply(0.75) };
        painter.circle_filled(tip, AXIS_NEG_DOT, Color32::from_black_alpha(90));
        painter.circle_stroke(tip, AXIS_NEG_DOT, Stroke::new(1.5, color));
        if hovered == Some((i, true)) {
            painter.circle_stroke(tip, AXIS_NEG_DOT + 2.0, Stroke::new(1.5, Color32::WHITE));
        }
    }
    for (i, d, depth) in axes {
        let tip = centre + d * AXIS_LENGTH;
        // Axes pointing away are drawn dimmer.
        let color = if depth < -0.05 { AXIS_COLORS[i].gamma_multiply(0.55) } else { AXIS_COLORS[i] };
        painter.line_segment([centre, tip], Stroke::new(2.0, color));
        painter.circle_filled(tip, AXIS_DOT, color);
        if hovered == Some((i, false)) {
            painter.circle_stroke(tip, AXIS_DOT + 1.5, Stroke::new(1.5, Color32::WHITE));
        }
        painter.text(tip, egui::Align2::CENTER_CENTER, ["X", "Y", "Z"][i], egui::FontId::proportional(9.5), Color32::from_gray(20));
    }
}

/// Temporal anti-aliasing progress: the view the average belongs to and how many frames it has.
/// With TAA off it remembers the view of the last drawn frame instead.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TaaState {
    last: Option<subcraft_render::ViewParams>,
    revision: u64,
    pub frame: u32,
    /// The last frame was drawn with TAA off (`frame` stays 0).
    off: bool,
}

/// The next temporal anti-aliasing frame for a view drawn with `params`: `Some(n)` draws frame
/// `n` of the average (1 starts it again, 0 draws a plain frame because TAA is off); `None` means
/// the image on screen is final: the average already has its `accumulations` frames, or TAA is
/// off and nothing changed since the last plain frame (issue #628: with TAA off every UI frame
/// re-rendered the whole scene, even while idle). `scene` is the document revision and whether
/// the renderer received anything this frame; any change to it or to `params` starts again.
pub fn taa_step(s: &mut TaaState, params: &subcraft_render::ViewParams, accumulations: Option<u32>, scene: (u64, bool)) -> Option<u32> {
    let key = subcraft_render::ViewParams { taa_frame: 0, ..*params };
    let changed = scene.1 || s.revision != scene.0 || s.last != Some(key);
    let Some(n) = accumulations.map(|n| n.clamp(1, 256)) else {
        let draw = changed || !s.off;
        *s = TaaState { last: Some(key), revision: scene.0, frame: 0, off: true };
        return draw.then_some(0);
    };
    if changed || s.off {
        s.frame = 0;
        s.off = false;
    }
    s.last = Some(key);
    s.revision = scene.0;
    if s.frame >= n {
        return None;
    }
    s.frame += 1;
    Some(s.frame)
}

/// Accumulation counts offered for temporal anti-aliasing.
pub const TAA_ACCUMULATIONS: [u32; 5] = [4, 8, 16, 32, 64];

/// The quick setup menu of a texture dropped on the model: one entry per channel of the texture
/// set; the pick adds a fill layer with the image in that channel. Esc or a click elsewhere
/// closes it.
pub fn drop_channel_menu(state: &mut UiState, ui: &Ui, now: f64) {
    let Some((at, path, spot)) = state.drop_channel_menu.clone() else { return };
    let mut decal = false;
    let channels: Vec<subcraft_core::ChannelKind> = state.session.selected_texture_set().channel_kinds().collect();
    let mut picked = None;
    let mut close = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let area = egui::Area::new(ui.id().with("drop_channel_menu")).order(egui::Order::Foreground).fixed_pos(at).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("image");
            // Dropped on the model: the image once, where it was dropped (a planar fill layer).
            if spot.is_some() {
                if ui.button("Place as a decal here").on_hover_text("Shows the image once where you dropped it, facing the surface. Drag it on the model to move it; the manipulator turns and scales it.").clicked() {
                    decal = true;
                }
                ui.separator();
            }
            ui.label(egui::RichText::new(format!("Fill a channel with {name}")).color(theme::TEXT_DIM()));
            for k in &channels {
                if ui.button(k.display_name()).clicked() {
                    picked = Some(*k);
                }
            }
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
    });
    if ui.input(|i| i.pointer.any_pressed()) && !area.response.contains_pointer() && picked.is_none() && !decal {
        close = true;
    }
    if let (true, Some(spot)) = (decal, spot) {
        match state.session.add_decal_layer(&path, spot) {
            Ok(name) => {
                state.gpu_dirty = true;
                // The manipulator comes up in Surface mode: dragging its centre slides the decal over the model.
                state.gizmo.visible = true;
                state.gizmo.mode = crate::projection_gizmo::GizmoMode::Surface;
                state.set_status(format!("Placed \"{name}\" as a decal. Drag its centre to move it over the model"), now);
            }
            Err(e) => state.set_status(e, now),
        }
        state.drop_channel_menu = None;
    } else if let Some(channel) = picked {
        match state.session.add_texture_layer_in(&path, channel) {
            Ok(name) => {
                state.gpu_dirty = true;
                state.set_status(format!("Added \"{name}\" filling {}", channel.display_name()), now);
            }
            Err(e) => state.set_status(e, now),
        }
        state.drop_channel_menu = None;
    } else if close {
        state.drop_channel_menu = None;
    }
}

/// Half length of the crosshair cursor's arms, in points.
pub const CROSSHAIR_ARM: f32 = 8.0;

/// The brush cursor at `at`: the outline circle of radius `r` or a crosshair (Painter's cursor
/// display). `strong` adds a dark underlay so the cursor reads on any surface.
/// `footprint`: the full preview's tip image and how many radii it spans from its centre.
#[allow(clippy::too_many_arguments)]
fn brush_mark(painter: &egui::Painter, at: Pos2, r: f32, hardness: f32, color: Color32, style: crate::viewport_bar::BrushCursor, strong: bool, footprint: Option<(egui::TextureId, f32)>) {
    // Full preview: the tip's footprint under the outline (main cursor only); without the
    // image, the falloff as translucent rings.
    if strong && style == crate::viewport_bar::BrushCursor::Full && let Some((texture, reach)) = footprint {
        let half = r * reach;
        painter.image(texture, Rect::from_center_size(at, egui::vec2(2.0 * half, 2.0 * half)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
    } else if strong && style == crate::viewport_bar::BrushCursor::Full {
        for (radius, width, strength) in crate::brush_cursor::preview_rings(r, hardness) {
            if strength > 0.0 && radius > 0.0 {
                // Slightly wider than their band so neighbours meet without gaps.
                painter.circle_stroke(at, radius, Stroke::new(width + 0.5, color.gamma_multiply(strength * crate::brush_cursor::PREVIEW_ALPHA)));
            }
        }
    }
    let mut strokes = Vec::new();
    if strong { strokes.push(Stroke::new(1.5, Color32::from_black_alpha(160))); }
    strokes.push(Stroke::new(1.0, color));
    for s in strokes {
        match style {
            crate::viewport_bar::BrushCursor::Outline | crate::viewport_bar::BrushCursor::Full => { painter.circle_stroke(at, r, s); }
            crate::viewport_bar::BrushCursor::Crosshair => {
                let (h, v) = (egui::vec2(CROSSHAIR_ARM, 0.0), egui::vec2(0.0, CROSSHAIR_ARM));
                painter.line_segment([at - h, at + h], s);
                painter.line_segment([at - v, at + v], s);
            }
        }
    }
}

/// Most symmetry cursors drawn (radial symmetry can make up to 64 copies).
const MAX_SYMMETRY_CURSORS: usize = 16;

/// Screen positions (physical pixels) of the symmetry copies of the brush point `p`, without
/// the brush itself, and whether each is visible: `depth_at` gives the depth of the model under
/// a screen point, and a copy farther than that (beyond a small tolerance) is behind it.
pub fn symmetry_cursors(camera: &subcraft_app::Camera, options: &subcraft_paint::StrokeOptions, center: glam::Vec3, p: glam::Vec3, depth_at: impl Fn(Vec2) -> Option<f32>) -> Vec<(Vec2, bool)> {
    let tolerance = |d: f32| d * 0.01 + 1e-4;
    options.symmetry_points(center, p).into_iter().skip(1).take(MAX_SYMMETRY_CURSORS).filter_map(|q| {
        let s = camera.project(q)?;
        let at = Vec2::new(s.x, s.y);
        let inside = at.x >= 0.0 && at.y >= 0.0 && at.x <= camera.viewport[0] as f32 && at.y <= camera.viewport[1] as f32;
        if !inside { return None; }
        let depth = camera.view.transform_point3(q).z.abs();
        let visible = depth_at(at).is_some_and(|d| depth <= d + tolerance(d));
        Some((at, visible))
    }).collect()
}

/// Bottom-left readout of the grid spacing, in scene units.
pub fn grid_unit_label(step: f32) -> String {
    let digits = if step >= 1.0 { 0 } else { (-step.log10()).ceil().clamp(0.0, 6.0) as usize };
    format!("Grid: {step:.digits$}")
}

/// Semi-transparent stencil image over the 3D view (hidden while N bypasses it), repeated along
/// its tiled axes.
/// Stencil keys shared by the 3D and 2D views: hold N to paint without it; hold S and drag to
/// place it (LMB rotate, Shift snaps to quarter turns; MMB move; RMB scale). `rect` is the view
/// the stencil is laid over. Returns whether S is editing the stencil (drags belong to it).
pub(crate) fn stencil_input(state: &mut UiState, ui: &Ui, response: &egui::Response, rect: Rect, mods: egui::Modifiers, delta: egui::Vec2) -> bool {
    // Shift is the only modifier allowed with S: it snaps the rotation to quarter turns.
    let (s_down, n_down) = ui.input(|i| (i.key_down(egui::Key::S) && !(i.modifiers.ctrl || i.modifiers.command || i.modifiers.alt), i.key_down(egui::Key::N) && !i.modifiers.any()));
    let typing = ui.ctx().egui_wants_keyboard_input();
    state.session.brush.stencil_bypass = n_down && !typing;
    // The Projection tool's S + drag places its pattern instead (Painter).
    if state.tool == Tool::Projection && s_down && !typing {
        if response.hovered() {
            projection_input(state, ui, response, rect, mods, delta);
        }
        return true;
    }
    let stencil_edit = s_down && !typing && state.session.brush.stencil.is_some();
    if stencil_edit && response.hovered() {
        let mut st = (**state.session.brush.stencil.as_ref().expect("checked above")).clone();
        let mut changed = false;
        // The free angle of the drag is kept apart so a snapped rotation follows the whole
        // gesture, not each small mouse step.
        let free_id = egui::Id::new("stencil-free-rotation");
        if response.dragged_by(PointerButton::Primary) {
            let free = ui.data(|d| d.get_temp::<f32>(free_id)).unwrap_or(st.rotation) + delta.x * 0.01;
            ui.data_mut(|d| d.insert_temp(free_id, free));
            st.rotation = stencil_drag_rotation(free, mods.shift);
            changed = true;
        } else {
            ui.data_mut(|d| d.remove::<f32>(free_id));
        }
        if response.dragged_by(PointerButton::Middle) {
            st.center += Vec2::new(delta.x / rect.width(), delta.y / rect.height());
            changed = true;
        }
        if response.dragged_by(PointerButton::Secondary) {
            st.scale = (st.scale * (-delta.y * 0.01).exp()).clamp(0.02, 8.0);
            changed = true;
        }
        if changed {
            state.session.brush.stencil = Some(std::sync::Arc::new(st));
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::AllScroll);
    }
    stencil_edit
}

/// Projection tool, S held: LMB drag turns the pattern about the view centre (Shift snaps to
/// quarter turns), MMB drag moves it with the mouse, RMB drag scales it about the centre.
fn projection_input(state: &mut UiState, ui: &Ui, response: &egui::Response, rect: Rect, mods: egui::Modifiers, delta: egui::Vec2) {
    let side = rect.width().min(rect.height()).max(1.0);
    let p = &mut state.session.brush.material.projection;
    let free_id = egui::Id::new("projection-free-rotation");
    if response.dragged_by(PointerButton::Primary) {
        let free = ui.data(|d| d.get_temp::<f32>(free_id)).unwrap_or(p.rotation_deg.to_radians()) + delta.x * 0.01;
        ui.data_mut(|d| d.insert_temp(free_id, free));
        projection_rotate(p, stencil_drag_rotation(free, mods.shift).to_degrees());
    } else {
        ui.data_mut(|d| d.remove::<f32>(free_id));
    }
    if response.dragged_by(PointerButton::Middle) {
        projection_move(p, Vec2::new(delta.x, delta.y) / side);
    }
    if response.dragged_by(PointerButton::Secondary) {
        projection_scale(p, (delta.y * 0.01).exp());
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::AllScroll);
}

/// The view centre in the camera projection's screen coordinates (the shorter side spans 0..1).
const PROJECTION_CENTRE: [f32; 2] = [0.5, 0.5];

/// Move the projected pattern by `d` (screen coordinates: a fraction of the view's shorter side)
/// so it follows the mouse.
pub fn projection_move(p: &mut subcraft_doc::Projection, d: Vec2) {
    let mut linear = p.clone();
    linear.offset = [0.0, 0.0];
    let step = linear.transform_2d([d.x, d.y]);
    p.offset = [p.offset[0] - step[0], p.offset[1] - step[1]];
}

/// Set the pattern's rotation, turning it about the view centre. The angle is kept within
/// -180..=180 (a whole turn maps the same): the Brush panel's Rotation slider clamps to that
/// range whenever it is shown, so a pattern dragged past 180 degrees jumped to another angle and
/// place while the panel was open.
pub fn projection_rotate(p: &mut subcraft_doc::Projection, degrees: f32) {
    if !degrees.is_finite() {
        return;
    }
    let centre = p.transform_2d(PROJECTION_CENTRE);
    let d = degrees.rem_euclid(360.0);
    p.rotation_deg = if d > 180.0 { d - 360.0 } else { d };
    keep_centre(p, centre);
}

/// Multiply the pattern's density by `factor` (above 1: smaller, more repeats) about the view
/// centre, within 1/50..50 tiles across.
pub fn projection_scale(p: &mut subcraft_doc::Projection, factor: f32) {
    if !factor.is_finite() || factor <= 0.0 {
        return;
    }
    let centre = p.transform_2d(PROJECTION_CENTRE);
    p.scale = p.scale.map(|s| (s * factor).clamp(0.02, 50.0));
    keep_centre(p, centre);
}

fn keep_centre(p: &mut subcraft_doc::Projection, uv: [f32; 2]) {
    p.offset = [0.0, 0.0];
    let now = p.transform_2d(PROJECTION_CENTRE);
    p.offset = [uv[0] - now[0], uv[1] - now[1]];
}

/// Painter's brush gestures, shared by the 3D and 2D views: Ctrl+RMB drag = size (left-right) /
/// hardness (up-down), Ctrl+LMB drag = flow / angle. `allowed` is false while the view's own
/// state rules them out (a stroke, the stencil, a text field). Returns whether Ctrl+LMB belongs
/// to the flow / angle drag (so the press must not start a stroke).
pub(crate) fn brush_gestures(state: &mut UiState, response: &egui::Response, mods: egui::Modifiers, delta: egui::Vec2, allowed: bool) -> bool {
    let gesture_ok = allowed && mods.command && !mods.alt;
    let brush_tool = matches!(state.tool, Tool::Brush | Tool::Eraser | Tool::Smudge | Tool::Clone | Tool::Projection);
    // Ctrl+Shift+LMB is the snapped straight line, so the flow / angle drag needs Shift up.
    let lmb_adjust = gesture_ok && !mods.shift && matches!(state.tool, Tool::Brush | Tool::Eraser | Tool::Smudge | Tool::Projection);
    if gesture_ok && brush_tool {
        let s = &mut state.session.brush.settings;
        if response.dragged_by(PointerButton::Secondary) {
            s.size = (s.size * (delta.x * 0.01).exp()).clamp(0.1, 100.0);
            s.hardness = (s.hardness - delta.y * 0.005).clamp(0.0, 1.0);
        } else if lmb_adjust && response.dragged_by(PointerButton::Primary) {
            s.flow = (s.flow + delta.x * 0.003).clamp(0.01, 1.0);
            s.angle_deg = (s.angle_deg + delta.y * 0.5).rem_euclid(360.0);
        }
    }
    lmb_adjust
}

/// Texture coordinates of the Projection tool's pattern at the corners of `view` (top-left,
/// top-right, bottom-right, bottom-left): the stroke's mapping, image UV = rotation · (scale · p)
/// + offset with p the screen point over the view's shorter side, centred.
pub fn projection_preview_uvs(view: Rect, projection: &subcraft_doc::Projection) -> [Pos2; 4] {
    let side = view.width().min(view.height()).max(1.0);
    let centre = view.center();
    [view.left_top(), view.right_top(), view.right_bottom(), view.left_bottom()].map(|q| {
        let p = [0.5 + (q.x - centre.x) / side, 0.5 + (q.y - centre.y) / side];
        let uv = projection.transform_2d(p);
        egui::pos2(uv[0], uv[1])
    })
}

/// The Projection tool's pattern tiled over the 3D view, as it will be painted (hidden during a
/// stroke): the preview channel's image, or the first image of the brush material.
fn draw_projection_preview(state: &mut UiState, ui: &Ui, painter: &egui::Painter, rect: Rect) {
    let display = state.stencil_display;
    if state.tool != Tool::Projection || state.painting || display.projection_opacity <= 0.0 {
        return;
    }
    let material = &state.session.brush.material;
    let Some(&id) = material.textures.get(&display.projection_channel).or_else(|| material.textures.values().next()) else { return };
    let Some(bitmap) = state.session.resources().bitmap(id).cloned() else { return };
    if state.projection_tex.as_ref().is_none_or(|(k, _)| *k != id) {
        let (w, h, rgba) = bitmap.preview_rgba8(512);
        let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        let options = egui::TextureOptions { wrap_mode: egui::TextureWrapMode::Repeat, ..egui::TextureOptions::LINEAR };
        state.projection_tex = Some((id, ui.ctx().load_texture("projection preview", img, options)));
    }
    let Some((_, tex)) = &state.projection_tex else { return };
    let uvs = projection_preview_uvs(rect, &state.session.brush.material.projection);
    let tint = Color32::from_white_alpha((display.projection_opacity.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut mesh = egui::Mesh::with_texture(tex.id());
    for (pos, uv) in [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].into_iter().zip(uvs) {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: tint });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.with_clip_rect(rect).add(egui::Shape::mesh(mesh));
}

pub(crate) fn draw_stencil(state: &mut UiState, ui: &Ui, painter: &egui::Painter, rect: Rect, size: [u32; 2]) {
    let Some(st) = state.session.brush.stencil.clone() else {
        state.stencil_tex = None;
        return;
    };
    let alpha = stencil_overlay_alpha(state.stencil_display, state.painting, state.session.brush.stencil_bypass);
    if alpha == 0 {
        return;
    }
    let key = std::sync::Arc::as_ptr(&st.bitmap) as usize;
    if state.stencil_tex.as_ref().is_none_or(|(k, _)| *k != key) {
        let (w, h, rgba) = st.bitmap.preview_rgba8(512);
        let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
        let tex = ui.ctx().load_texture("stencil", img, egui::TextureOptions::LINEAR);
        state.stencil_tex = Some((key, tex));
    }
    let Some((_, tex)) = &state.stencil_tex else { return };
    let to_ui = |v: glam::Vec2| egui::pos2(rect.min.x + v.x * rect.width() / size[0] as f32, rect.min.y + v.y * rect.height() / size[1] as f32);
    let c = st.corners(size);
    let tint = Color32::from_white_alpha(alpha);
    let mut mesh = egui::Mesh::with_texture(tex.id());
    for offset in st.copy_offsets(size) {
        let base = mesh.vertices.len() as u32;
        for (p, uv) in c.iter().zip([egui::pos2(0.0, 0.0), egui::pos2(1.0, 0.0), egui::pos2(1.0, 1.0), egui::pos2(0.0, 1.0)]) {
            mesh.vertices.push(egui::epaint::Vertex { pos: to_ui(*p + offset), uv, color: tint });
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    painter.with_clip_rect(rect).add(egui::Shape::mesh(mesh));
    let outline: Vec<egui::Pos2> = c.iter().map(|p| to_ui(*p)).collect();
    painter.with_clip_rect(rect).add(egui::Shape::closed_line(outline, Stroke::new(1.0, Color32::from_white_alpha(90))));
}

#[cfg(test)]
mod tests {
    /// The 3D and 2D views' stencil badge: "Stencil on" with Clear stencil, Reset only while S is held.
    #[test]
    fn stencil_badge_shows_while_a_stencil_is_on_and_clear_takes_it_off() {
        fn find(shapes: &[egui::epaint::ClippedShape], text: &str) -> Option<Pos2> {
            fn walk(shape: &egui::epaint::Shape, text: &str) -> Option<Pos2> {
                match shape {
                    egui::epaint::Shape::Text(t) if t.galley.text().ends_with(text) => Some(t.pos + t.galley.size() * 0.5),
                    egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| walk(s, text)),
                    _ => None,
                }
            }
            shapes.iter().find_map(|s| walk(&s.shape, text))
        }
        let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::cube(2.0), 64), None);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let corner = egui::pos2(790.0, 10.0);
        let mut frame = |state: &mut UiState, editing: bool, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
            let mut badge = None;
            let mut out = ctx.run_ui(input, |ui| badge = stencil_badge(state, ui, corner, editing, 1.0));
            out.textures_delta.clear();
            (badge, out.shapes)
        };
        let (badge, _) = frame(&mut state, false, vec![]);
        assert!(badge.is_none(), "nothing without a stencil");

        let bitmap = std::sync::Arc::new(subcraft_image::Bitmap::new_u8(4, 4, 1, vec![255; 16]));
        state.session.brush.stencil = Some(std::sync::Arc::new(subcraft_paint::Stencil::new(bitmap)));
        let (badge, shapes) = frame(&mut state, false, vec![]);
        let badge = badge.expect("a badge while a stencil is on");
        assert!(badge.right() <= corner.x + 0.5 && badge.top() >= corner.y - 0.5, "anchored at its top-right corner: {badge:?}");
        assert!(find(&shapes, "Stencil on").is_some());
        assert!(find(&shapes, "Reset stencil").is_none(), "Reset only while S is held");
        let (_, shapes) = frame(&mut state, true, vec![]);
        assert!(find(&shapes, "Reset stencil").is_some());

        let clear = find(&shapes, "Clear stencil").expect("a Clear stencil button");
        let press = |pressed| egui::Event::PointerButton { pos: clear, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        frame(&mut state, false, vec![egui::Event::PointerMoved(clear), press(true)]);
        frame(&mut state, false, vec![press(false)]);
        assert!(state.session.brush.stencil.is_none(), "Clear stencil takes it off the brush");
        assert!(state.status.as_ref().is_some_and(|(m, _)| m.contains("Stencil removed")));
        assert!(frame(&mut state, false, vec![]).0.is_none(), "and the badge goes");
    }

    use super::*;
    use crate::state::BrushNotice;

    #[test]
    fn taa_counts_frames_while_still_restarts_on_change_and_stops_when_done() {
        let view = subcraft_render::ViewParams::new(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY);
        let mut s = TaaState::default();
        assert_eq!(taa_step(&mut s, &view, None, (0, false)), Some(0), "off");
        let steps: Vec<_> = (0..6).map(|_| taa_step(&mut s, &view, Some(4), (0, false))).collect();
        assert_eq!(steps, [Some(1), Some(2), Some(3), Some(4), None, None], "four frames, then the image is final");
        // The frame number itself does not count as a change.
        let numbered = subcraft_render::ViewParams { taa_frame: 9, ..view };
        assert_eq!(taa_step(&mut s, &numbered, Some(4), (0, false)), None);
        // A moved camera, an edit and a GPU upload each start again.
        let moved = subcraft_render::ViewParams { eye: glam::Vec3::X, ..view };
        assert_eq!(taa_step(&mut s, &moved, Some(4), (0, false)), Some(1));
        assert_eq!(taa_step(&mut s, &moved, Some(4), (0, false)), Some(2));
        assert_eq!(taa_step(&mut s, &moved, Some(4), (1, false)), Some(1), "document revision changed");
        assert_eq!(taa_step(&mut s, &moved, Some(4), (1, true)), Some(1), "the renderer received new data");
        assert_eq!(taa_step(&mut s, &moved, Some(4), (1, false)), Some(2));
        // Turning it off forgets the average and draws one plain frame.
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), Some(0));
        assert_eq!(s.frame, 0);
    }

    /// Issue #628: with TAA off every UI frame re-rendered the whole 3D scene while idle.
    #[test]
    fn with_taa_off_the_scene_renders_only_when_something_changed() {
        let view = subcraft_render::ViewParams::new(glam::Mat4::IDENTITY, glam::Mat4::IDENTITY);
        let mut s = TaaState::default();
        assert_eq!(taa_step(&mut s, &view, None, (0, false)), Some(0), "the first frame draws");
        for _ in 0..5 {
            assert_eq!(taa_step(&mut s, &view, None, (0, false)), None, "idle frames keep the image");
        }
        let moved = subcraft_render::ViewParams { eye: glam::Vec3::X, ..view };
        assert_eq!(taa_step(&mut s, &moved, None, (0, false)), Some(0), "camera moved");
        assert_eq!(taa_step(&mut s, &moved, None, (0, false)), None);
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), Some(0), "document edited");
        assert_eq!(taa_step(&mut s, &moved, None, (1, true)), Some(0), "new GPU data");
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), None);
        // The frame number does not count as a change.
        assert_eq!(taa_step(&mut s, &subcraft_render::ViewParams { taa_frame: 3, ..moved }, None, (1, false)), None);
        // Turning TAA on starts an average; turning it off again draws one plain frame.
        assert_eq!(taa_step(&mut s, &moved, Some(4), (1, false)), Some(1));
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), Some(0));
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), None);
        // A reset state (target resized or lost) draws again.
        s = TaaState::default();
        assert_eq!(taa_step(&mut s, &moved, None, (1, false)), Some(0));
    }

    #[test]
    fn the_grid_readout_sits_in_the_corner_or_above_the_hints() {
        let view = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 600.0));
        assert_eq!(grid_readout_anchor(view, None), egui::pos2(110.0, 640.0));
        let plate = Rect::from_min_max(egui::pos2(110.0, 560.0), egui::pos2(400.0, 640.0));
        let above = grid_readout_anchor(view, Some(plate));
        assert_eq!(above, egui::pos2(110.0, 554.0));
        assert!(above.y < plate.top(), "never on the hints");
    }

    /// QA 2026-11: S + drag turned the pattern past 180 degrees, and the Brush panel's slider
    /// (-180..180) then clamped it: the pattern jumped while the panel was open.
    #[test]
    fn projection_turns_stay_within_the_sliders_range() {
        let mut p = subcraft_doc::Projection::default();
        p.scale = [2.0, 2.0];
        p.offset = [0.1, -0.3];
        let mut unwrapped = p;
        unwrapped.rotation_deg = 270.0;
        keep_centre(&mut unwrapped, p.transform_2d(PROJECTION_CENTRE));
        projection_rotate(&mut p, 270.0);
        assert_eq!(p.rotation_deg, -90.0);
        for s in [[0.0, 0.0], [1.0, 0.3], [0.5, 0.5]] {
            let (a, b) = (p.transform_2d(s), unwrapped.transform_2d(s));
            assert!((a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4, "the same pattern: {a:?} vs {b:?}");
        }
        for degrees in [-540.0f32, -181.0, 180.0, 359.0, 725.0] {
            projection_rotate(&mut p, degrees);
            assert!((-180.0..=180.0).contains(&p.rotation_deg), "{degrees}: {}", p.rotation_deg);
        }
        let kept = p;
        projection_rotate(&mut p, f32::NAN);
        assert_eq!(p, kept);
    }

    #[test]
    fn projection_drags_move_turn_and_scale_the_pattern_about_the_view() {
        let mut p = subcraft_doc::Projection::default();
        p.scale = [2.0, 2.0];
        p.offset = [0.1, -0.3];
        let at = |p: &subcraft_doc::Projection, s: [f32; 2]| p.transform_2d(s);
        // Moving: the pattern point under a screen point follows the mouse.
        let before = at(&p, [0.3, 0.4]);
        projection_move(&mut p, Vec2::new(0.05, -0.02));
        let after = at(&p, [0.35, 0.38]);
        assert!((before[0] - after[0]).abs() < 1e-5 && (before[1] - after[1]).abs() < 1e-5, "{before:?} vs {after:?}");
        // Turning and scaling keep the view centre on the same pattern point.
        let centre = at(&p, [0.5, 0.5]);
        let corner = at(&p, [0.0, 0.0]);
        projection_rotate(&mut p, 90.0);
        assert_eq!(p.rotation_deg, 90.0);
        let c = at(&p, [0.5, 0.5]);
        assert!((c[0] - centre[0]).abs() < 1e-5 && (c[1] - centre[1]).abs() < 1e-5);
        assert!((at(&p, [0.0, 0.0])[0] - corner[0]).abs() > 0.1, "other points turn");
        projection_scale(&mut p, 2.0);
        assert_eq!(p.scale, [4.0, 4.0]);
        let c = at(&p, [0.5, 0.5]);
        assert!((c[0] - centre[0]).abs() < 1e-4 && (c[1] - centre[1]).abs() < 1e-4);
        // Scale limits and broken factors.
        projection_scale(&mut p, 1e6);
        assert_eq!(p.scale, [50.0, 50.0]);
        let kept = p.clone();
        projection_scale(&mut p, f32::NAN);
        assert_eq!(p, kept);
    }

    #[test]
    fn the_projection_preview_uses_the_strokes_screen_mapping() {
        let view = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 400.0));
        let mut p = subcraft_doc::Projection::default();
        p.scale = [2.0, 3.0];
        p.rotation_deg = 30.0;
        p.offset = [0.25, -0.5];
        let uvs = projection_preview_uvs(view, &p);
        // The corners in the stroke's screen coordinates: the shorter side (400) spans 0..1,
        // centred, so the wider side reaches -0.5..1.5.
        let expected = [[-0.5, 0.0], [1.5, 0.0], [1.5, 1.0], [-0.5, 1.0]].map(|s| p.transform_2d(s));
        for (uv, e) in uvs.iter().zip(expected) {
            assert!((uv.x - e[0]).abs() < 1e-4 && (uv.y - e[1]).abs() < 1e-4, "{uv:?} vs {e:?}");
        }
        // The plain projection maps the centred square onto one tile.
        let plain = projection_preview_uvs(Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 300.0)), &subcraft_doc::Projection::default());
        assert_eq!(plain, [egui::pos2(0.0, 0.0), egui::pos2(1.0, 0.0), egui::pos2(1.0, 1.0), egui::pos2(0.0, 1.0)]);
    }

    #[test]
    fn mirror_planes_cut_through_the_centre_and_reach_past_the_model() {
        let b = subcraft_mesh::Aabb { min: glam::Vec3::new(-1.0, 0.0, -2.0), max: glam::Vec3::new(3.0, 2.0, 2.0) };
        let x = mirror_plane_corners(&b, 0);
        assert!(x.iter().all(|p| p.x == 1.0), "the X plane sits at the centre x: {x:?}");
        assert_eq!((x[0].y, x[2].y, x[0].z, x[2].z), (1.0 - 1.1, 1.0 + 1.1, -2.2, 2.2), "10 % past the model");
        let y = mirror_plane_corners(&b, 1);
        assert!(y.iter().all(|p| p.y == 1.0));
        // Corners go around the rectangle: opposite corners share no coordinate in the plane.
        for c in [x, y, mirror_plane_corners(&b, 2)] {
            let (d1, d2) = (c[2] - c[0], c[3] - c[1]);
            assert!((d1.length() - d2.length()).abs() < 1e-5 && d1.dot(d2).abs() < d1.length_squared(), "{c:?}");
        }
        // A flat model (no thickness along Y) still gets a visible Z plane height.
        let flat = subcraft_mesh::Aabb { min: glam::Vec3::new(-1.0, 0.0, -1.0), max: glam::Vec3::new(1.0, 0.0, 1.0) };
        let z = mirror_plane_corners(&flat, 2);
        assert!((z[2].y - z[0].y) > 0.1, "{z:?}");
    }

    #[test]
    fn symmetry_cursors_sit_on_the_mirrored_points_and_know_when_they_are_hidden() {
        let camera = subcraft_app::Camera {
            view: glam::Mat4::look_at_rh(glam::Vec3::new(0.0, 0.0, 10.0), glam::Vec3::ZERO, glam::Vec3::Y),
            proj: glam::Mat4::perspective_rh(40f32.to_radians(), 1.0, 0.1, 100.0),
            viewport: [400, 400],
        };
        let mirror_x = subcraft_paint::StrokeOptions { symmetry: [true, false, false], ..Default::default() };
        let p = glam::Vec3::new(1.0, 0.5, 0.0);
        // Nothing in front: the copy is visible, at the mirror image of the brush on screen.
        let cursors = symmetry_cursors(&camera, &mirror_x, glam::Vec3::ZERO, p, |_| Some(10.0));
        assert_eq!(cursors.len(), 1);
        let brush = camera.project(p).unwrap();
        let (at, visible) = cursors[0];
        assert!(visible);
        assert!((at.x - (400.0 - brush.x)).abs() < 1e-2 && (at.y - brush.y).abs() < 1e-2, "{at} vs brush {brush}");
        // The model is nearer there: the copy is behind it.
        let hidden = symmetry_cursors(&camera, &mirror_x, glam::Vec3::ZERO, p, |_| Some(5.0));
        assert!(!hidden[0].1);
        // No symmetry, no cursors; a copy off screen is left out.
        assert!(symmetry_cursors(&camera, &Default::default(), glam::Vec3::ZERO, p, |_| Some(10.0)).is_empty());
        let off = symmetry_cursors(&camera, &mirror_x, glam::Vec3::new(40.0, 0.0, 0.0), p, |_| Some(10.0));
        assert!(off.is_empty(), "the mirror image at x = 79 is outside the view");
        // Radial symmetry draws at most MAX_SYMMETRY_CURSORS.
        let many = subcraft_paint::StrokeOptions { radial: subcraft_paint::RadialSymmetry { enabled: true, axis: 2, count: 64, center_offset: [0.0; 3], flip: false }, ..Default::default() };
        assert_eq!(symmetry_cursors(&camera, &many, glam::Vec3::ZERO, glam::Vec3::new(0.5, 0.0, 0.0), |_| Some(10.0)).len(), MAX_SYMMETRY_CURSORS);
    }

    #[test]
    fn the_axis_indicator_follows_the_camera_and_draws_far_axes_first() {
        // Looking straight down -Z: X to the right, Y up, Z towards the viewer (a dot, drawn last).
        let front = glam::Mat4::look_at_rh(glam::Vec3::new(0.0, 0.0, 5.0), glam::Vec3::ZERO, glam::Vec3::Y);
        let axes = axis_indicator(front);
        let get = |i: usize| axes.iter().find(|a| a.0 == i).copied().unwrap();
        assert!((get(0).1 - egui::vec2(1.0, 0.0)).length() < 1e-5, "X points right");
        assert!((get(1).1 - egui::vec2(0.0, -1.0)).length() < 1e-5, "Y points up the screen");
        assert!(get(2).1.length() < 1e-5 && get(2).2 > 0.9, "Z faces the viewer");
        assert_eq!(axes[2].0, 2, "the axis towards the viewer is drawn last");
        // Orbiting to the right side (+X): Z now points left, X at the viewer.
        let side = glam::Mat4::look_at_rh(glam::Vec3::new(5.0, 0.0, 0.0), glam::Vec3::ZERO, glam::Vec3::Y);
        let axes = axis_indicator(side);
        let get = |i: usize| axes.iter().find(|a| a.0 == i).copied().unwrap();
        assert!((get(2).1 - egui::vec2(-1.0, 0.0)).length() < 1e-5, "Z points left from the +X side: {:?}", get(2).1);
        assert_eq!(axes[2].0, 0);
        // The orbit camera's three-quarter view: every axis visible, depths sorted.
        let b = subcraft_mesh::Aabb { min: glam::Vec3::splat(-1.0), max: glam::Vec3::splat(1.0) };
        let axes = axis_indicator(crate::orbit::OrbitCamera::framing(&b).view());
        assert!(axes.windows(2).all(|w| w[0].2 <= w[1].2));
        assert!(axes.iter().all(|a| a.1.length() > 0.2 && a.1.length() <= 1.0 + 1e-5));
    }

    #[test]
    fn clicks_on_the_axis_indicator_find_the_nearest_dot() {
        let c = egui::pos2(100.0, 100.0);
        // Looking down -Z: X right, Y up, +Z dot on the centre over the -Z ring.
        let front = glam::Mat4::look_at_rh(glam::Vec3::new(0.0, 0.0, 5.0), glam::Vec3::ZERO, glam::Vec3::Y);
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(AXIS_LENGTH, 0.0)), Some((0, false)));
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(-AXIS_LENGTH, 0.0)), Some((0, true)));
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(0.0, -AXIS_LENGTH)), Some((1, false)), "screen up is +Y");
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(0.0, AXIS_LENGTH)), Some((1, true)));
        assert_eq!(axis_indicator_hit(front, c, c), Some((2, false)), "the dot facing the viewer wins over the ring behind it");
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(12.0, 12.0)), None, "between dots");
        assert_eq!(axis_indicator_hit(front, c, c + egui::vec2(AXIS_LENGTH + 9.0, 0.0)), None);
        // From the back the -Z ring faces the viewer and wins.
        let back = glam::Mat4::look_at_rh(glam::Vec3::new(0.0, 0.0, -5.0), glam::Vec3::ZERO, glam::Vec3::Y);
        assert_eq!(axis_indicator_hit(back, c, c), Some((2, true)));
        // End to end: clicking Z from the three-quarter view gives Front, again gives Back.
        let b = subcraft_mesh::Aabb { min: glam::Vec3::splat(-1.0), max: glam::Vec3::splat(1.0) };
        let mut cam = crate::orbit::OrbitCamera::framing(&b);
        let z_tip = |cam: &crate::orbit::OrbitCamera| {
            let (_, d, _) = axis_indicator(cam.view()).into_iter().find(|a| a.0 == 2).unwrap();
            c + d * AXIS_LENGTH
        };
        let (axis, neg) = axis_indicator_hit(cam.view(), c, z_tip(&cam)).unwrap();
        cam.set_axis_view(crate::orbit::AxisView::clicked(axis, neg, cam.axis_view()));
        assert_eq!(cam.axis_view(), Some(crate::orbit::AxisView::Front));
        let (axis, neg) = axis_indicator_hit(cam.view(), c, z_tip(&cam)).unwrap();
        cam.set_axis_view(crate::orbit::AxisView::clicked(axis, neg, cam.axis_view()));
        assert_eq!(cam.axis_view(), Some(crate::orbit::AxisView::Back));
    }

    #[test]
    fn the_straight_line_preview_ends_where_the_click_draws() {
        let from = Vec2::new(100.0, 100.0);
        let cursor = Vec2::new(200.0, 104.0);
        assert_eq!(straight_line_end(from, cursor, false), cursor);
        let snapped = straight_line_end(from, cursor, true);
        assert_eq!(snapped, crate::nav::snap_line_end(from, cursor, 5.0));
        assert!((snapped.y - from.y).abs() < 1e-3, "a near-horizontal line snaps flat: {snapped}");
    }

    #[test]
    fn the_camera_frame_is_the_largest_centred_picture_of_its_ratio() {
        let view = Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(800.0, 600.0));
        // 16:9 in a 4:3 view: full width, bars above and below.
        let wide = camera_frame_rect(view, 16.0 / 9.0);
        assert_eq!((wide.width(), wide.height(), wide.center()), (800.0, 450.0, view.center()));
        // A square: full height, bars left and right.
        let square = camera_frame_rect(view, 1.0);
        assert_eq!((square.width(), square.height(), square.center()), (600.0, 600.0, view.center()));
        assert_eq!(camera_frame_rect(view, 4.0 / 3.0), view, "the view's own ratio fills it");
        for bad in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(camera_frame_rect(view, bad), view);
        }
        assert_eq!((grid_unit_label(0.2), grid_unit_label(5.0), grid_unit_label(0.05), grid_unit_label(100.0)), ("Grid: 0.2".to_string(), "Grid: 5".to_string(), "Grid: 0.05".to_string(), "Grid: 100".to_string()));
    }

    fn draw(state: &mut UiState, ctx: &egui::Context, time: f64) -> Vec<egui::epaint::ClippedShape> {
        let rect = Rect::from_min_size(egui::pos2(200.0, 80.0), egui::vec2(600.0, 400.0));
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 600.0))), ..Default::default() }, |ui| {
            let painter = ui.painter_at(rect);
            brush_notice(state, ui, &painter, rect, time);
        });
        out.textures_delta.clear();
        out.shapes
    }

    #[test]
    fn brush_notice_sits_in_the_viewport_top_left_and_fades_away() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::cube(2.0), 64), None);
        state.brush_notice = Some(BrushNotice { name: "Scratches".into(), tip: "Scratches".into(), since: 1.0 });
        let text = |shapes: &[egui::epaint::ClippedShape]| shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Brush: Scratches" => Some((t.pos, t.fallback_color, t.override_text_color)),
            _ => None,
        });
        let (pos, ..) = text(&draw(&mut state, &ctx, 1.2)).expect("notice drawn");
        assert!(pos.x > 200.0 && pos.x < 240.0 && pos.y > 80.0 && pos.y < 110.0, "anchored inside the top-left corner: {pos:?}");
        assert!(text(&draw(&mut state, &ctx, 1.0 + BrushNotice::HOLD + BrushNotice::FADE * 0.5)).is_some(), "still fading");
        assert!(text(&draw(&mut state, &ctx, 1.0 + BrushNotice::HOLD + BrushNotice::FADE + 0.01)).is_none());
        assert!(state.brush_notice.is_none(), "expired notice is cleared");
    }
}


/// Pen pressure for this frame's input events, as `(this frame, carried to the next frame)`.
/// egui forwards pen/finger contacts as touch events; a pen reports its force (0..1), a finger or
/// a mouse none, which counts as full pressure. This frame's value is the last contact force seen
/// in the frame (or the carried one when there was none). The carried value is kept while the
/// contact lasts and resets to full on release, so a later mouse stroke isn't light.
pub(crate) fn pen_pressure(events: &[egui::Event], current: f32) -> (f32, f32) {
    let mut frame = None;
    let mut carried = current;
    for event in events {
        if let egui::Event::Touch { phase, force, .. } = event {
            match phase {
                egui::TouchPhase::End | egui::TouchPhase::Cancel => carried = 1.0,
                _ => {
                    let f = force.map_or(1.0, |f| f.clamp(0.0, 1.0));
                    frame = Some(f);
                    carried = f;
                }
            }
        }
    }
    (frame.unwrap_or(current), carried)
}

#[cfg(test)]
mod pressure_tests {
    use super::pen_pressure;

    fn touch(phase: egui::TouchPhase, force: Option<f32>) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos: egui::Pos2::ZERO,
            force,
        }
    }

    #[test]
    fn mouse_stays_full_pressure() {
        assert_eq!(pen_pressure(&[], 1.0), (1.0, 1.0));
    }

    #[test]
    fn pen_force_is_followed_and_reset_on_release() {
        let (p, c) = pen_pressure(&[touch(egui::TouchPhase::Start, Some(0.25))], 1.0);
        assert_eq!((p, c), (0.25, 0.25));
        let (p, c) = pen_pressure(&[], c);
        assert_eq!((p, c), (0.25, 0.25), "kept while the pen stays down");
        let (p, c) = pen_pressure(&[touch(egui::TouchPhase::Move, Some(0.8))], c);
        assert_eq!((p, c), (0.8, 0.8));
        assert_eq!(pen_pressure(&[touch(egui::TouchPhase::End, Some(0.0))], c).1, 1.0);
    }

    #[test]
    fn a_tap_within_one_frame_paints_with_the_tap_force() {
        // Touch down, press and lift all arrive in one frame (a quick tap on a slow frame): the
        // stroke that starts this frame uses the tap's light force, not full pressure.
        let events = [touch(egui::TouchPhase::Start, Some(0.2)), touch(egui::TouchPhase::End, Some(0.0))];
        assert_eq!(pen_pressure(&events, 1.0), (0.2, 1.0));
    }

    #[test]
    fn finger_without_force_is_full_pressure() {
        assert_eq!(pen_pressure(&[touch(egui::TouchPhase::Start, None)], 0.3), (1.0, 1.0));
    }
}

fn size_scale(rect: Rect, camera: &subcraft_app::Camera) -> Vec2 {
    Vec2::new(camera.viewport[0] as f32 / rect.width(), camera.viewport[1] as f32 / rect.height())
}

/// On-model handles for the selected text layer: centre = move (Shift+drag rotates), square corner =
/// scale, top circle = rotate. Drags coalesce into one undo step. Returns true while the pointer is
/// over a handle or dragging one, so the brush does not paint under it.
fn text_gizmo(state: &mut UiState, ui: &mut Ui, camera: &subcraft_app::Camera, rect: Rect, pixel_scale: Vec2, now: f64) -> bool {
    let Some(decal) = state.session.selected_text().cloned() else { return false };
    let Some(c) = pen_position(state, camera, rect, decal.center) else { return false };
    let painter = ui.painter_at(rect);
    let accent = theme::ACCENT();
    let corner = c + egui::vec2(36.0, 36.0);
    let top = c + egui::vec2(0.0, -40.0);
    let handles = [
        ("text_gizmo_move", c, 9.0),
        ("text_gizmo_scale", corner, 7.0),
        ("text_gizmo_rotate", top, 7.0),
    ];
    painter.line_segment([c, top], egui::Stroke::new(1.0, accent));
    painter.rect_stroke(Rect::from_two_pos(c, corner), 0.0, egui::Stroke::new(1.0, accent), egui::StrokeKind::Middle);
    let mut busy = false;
    let mut ended = false;
    let mut moved: Option<(&str, Vec2, Option<Pos2>)> = None;
    for (id, pos, r) in handles {
        let resp = ui.interact(Rect::from_center_size(pos, egui::vec2(r * 2.0 + 6.0, r * 2.0 + 6.0)), egui::Id::new(id), egui::Sense::click_and_drag());
        busy |= resp.hovered() || resp.dragged();
        let fill = if resp.hovered() || resp.dragged() { accent } else { theme::BG_0() };
        match id {
            "text_gizmo_move" => { painter.circle_filled(pos, r, fill); painter.circle_stroke(pos, r, egui::Stroke::new(1.5, accent)); }
            "text_gizmo_scale" => { painter.rect_filled(Rect::from_center_size(pos, egui::vec2(r * 2.0, r * 2.0)), 1.0, fill); }
            _ => { painter.circle_filled(pos, r, fill); painter.circle_stroke(pos, r, egui::Stroke::new(1.5, accent)); }
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(if id == "text_gizmo_move" { egui::CursorIcon::Grab } else { egui::CursorIcon::ResizeNeSw });
            resp.clone().on_hover_text(match id { "text_gizmo_move" => "Drag to move the text on the surface (Shift+drag rotates)", "text_gizmo_scale" => "Drag to scale", _ => "Drag left or right to rotate" });
        }
        if resp.dragged() { moved = Some((id, Vec2::new(resp.drag_delta().x, resp.drag_delta().y), resp.interact_pointer_pos())); }
        if resp.drag_stopped() { ended = true; }
    }
    if let Some((id, delta, ptr)) = moved {
        let shift = ui.input(|i| i.modifiers.shift);
        let result = match (id, shift) {
            ("text_gizmo_move", false) => match ptr {
                Some(p) => state.session.drag_selected_text_to(camera, Vec2::new((p.x - rect.min.x) * pixel_scale.x, (p.y - rect.min.y) * pixel_scale.y)),
                None => Ok(()),
            },
            ("text_gizmo_scale", _) => {
                let mut d = decal.clone();
                d.size = (d.size * (1.0 + delta.x / 120.0)).clamp(subcraft_doc::TextDecal::MIN_SIZE, subcraft_doc::TextDecal::MAX_SIZE);
                state.session.update_selected_text_live(d)
            }
            _ => {
                let mut d = decal.clone();
                d.rotation += delta.x * 0.5f32.to_radians();
                state.session.update_selected_text_live(d)
            }
        };
        match result { Ok(()) => state.gpu_dirty = true, Err(e) => state.set_status(format!("Text: {e}"), now) }
    }
    if ended { state.session.end_text_gesture(); }
    busy
}
