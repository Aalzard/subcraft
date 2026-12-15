use glam::{Vec2, Vec3};
use subcraft_app::{Camera, Command, NewLayer, Session, pen::{Handle, PenEditor, PenHit}};
use subcraft_core::{ChannelKind, ChannelValue, ObjectId};
use subcraft_doc::{LayerContent, LayerKind};

fn session() -> Session {
    let mut s = Session::new(subcraft_mesh::primitives::cube(2.0), 128);
    s.brush.material = subcraft_paint::BrushMaterial::with(&[(ChannelKind::BaseColor, ChannelValue::rgb(1.0, 0.0, 0.0))]); s
}

fn finish(editor: &mut PenEditor, s: &mut Session) {
    for _ in 0..10000 { if !editor.poll(s, 16384).unwrap() { return; } }
    panic!("pen raster job did not finish");
}

fn point(editor: &mut PenEditor, s: &mut Session, p: Vec2) {
    editor.begin(s, p, None).unwrap(); editor.release(s).unwrap(); finish(editor, s);
}

fn pen(s: &Session) -> &subcraft_doc::PenPath {
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() }; p.path.as_ref().unwrap()
}

#[test]
fn click_drag_creates_editable_curve_as_one_history_entry_per_gesture() {
    let mut s = session(); let mut editor = PenEditor::default(); let before = s.document().clone();
    editor.begin(&s, Vec2::new(0.2, 0.5), None).unwrap(); editor.drag_to(Vec2::new(0.2, 0.2), false); editor.release(&s).unwrap();
    assert_eq!(s.document(), &before); assert!(editor.is_pending());
    finish(&mut editor, &mut s); let layer = s.selection().layer.unwrap();
    assert_eq!(s.selected_layer().unwrap().kind(), LayerKind::Path); assert_eq!(s.history().entries().len(), 2);
    assert_eq!(pen(&s).anchors[0].incoming, Vec2::new(0.0, 0.3));
    point(&mut editor, &mut s, Vec2::new(0.8, 0.5)); let after = s.document().clone();
    assert_eq!(s.selection().layer, Some(layer)); assert_eq!(pen(&s).anchors.len(), 2);
    s.execute(Command::Undo).unwrap(); assert_eq!(pen(&s).anchors.len(), 1);
    s.execute(Command::Redo).unwrap(); assert_eq!(s.document(), &after);
}

#[test]
fn moving_points_preserves_tangents_shift_separates_handles_and_cancel_is_lossless() {
    let mut s = session(); let mut editor = PenEditor::default(); point(&mut editor, &mut s, Vec2::splat(0.4));
    let id = pen(&s).anchors[0].id;
    editor.begin(&s, Vec2::splat(0.4), Some(PenHit { anchor: id, handle: Handle::Outgoing })).unwrap();
    editor.drag_to(Vec2::new(0.6, 0.4), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let tangents = (pen(&s).anchors[0].incoming, pen(&s).anchors[0].outgoing);
    editor.begin(&s, Vec2::splat(0.4), Some(PenHit { anchor: id, handle: Handle::Anchor })).unwrap();
    editor.drag_to(Vec2::splat(0.5), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    assert_eq!((pen(&s).anchors[0].incoming, pen(&s).anchors[0].outgoing), tangents);
    editor.begin(&s, Vec2::splat(0.5), Some(PenHit { anchor: id, handle: Handle::Incoming })).unwrap();
    editor.drag_to(Vec2::new(0.3, 0.7), true); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(pen(&s).anchors[0].outgoing, tangents.1);
    let before = s.document().clone(); let count = s.history().entries().len();
    editor.begin(&s, Vec2::splat(0.5), Some(PenHit { anchor: id, handle: Handle::Anchor })).unwrap(); editor.drag_to(Vec2::ZERO, false); editor.cancel();
    assert!(!editor.poll(&mut s, 100).unwrap()); assert_eq!(s.document(), &before); assert_eq!(s.history().entries().len(), count);
}

#[test]
fn pending_jobs_survive_selection_changes_but_cannot_overwrite_document_or_scene_changes() {
    let mut s = session(); let mut editor = PenEditor::default(); let base = s.selection().layer;
    editor.begin(&s, Vec2::splat(0.5), None).unwrap(); editor.release(&s).unwrap();
    s.execute(Command::SelectLayer(None)).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(s.selection().layer, None); assert!(s.selected_texture_set().layers.iter().any(|l| l.kind() == LayerKind::Path));
    s.execute(Command::SelectLayer(base)).unwrap(); editor.new_path(&s);
    editor.begin(&s, Vec2::splat(0.6), None).unwrap(); editor.release(&s).unwrap();
    s.execute(Command::DeleteLayer(base.unwrap())).unwrap(); let before = s.document().clone();
    assert!(editor.poll(&mut s, usize::MAX).is_err()); assert_eq!(s.document(), &before);
    s.execute(Command::AddLayer(NewLayer::Fill)).unwrap();
    editor.begin(&s, Vec2::splat(0.3), None).unwrap(); editor.release(&s).unwrap();
    let mut other = Session::from_parts(s.scene().mesh.as_ref().clone(), s.document().clone(), s.resources().clone(), "reloaded");
    assert!(editor.poll(&mut other, usize::MAX).is_err());
}

#[test]
fn finish_keeps_pending_work_and_new_path_uses_a_separate_layer() {
    let mut s = session(); let mut editor = PenEditor::default();
    editor.begin(&s, Vec2::splat(0.4), None).unwrap(); editor.release(&s).unwrap(); editor.finish_path();
    finish(&mut editor, &mut s); let first = s.selection().layer.unwrap();
    point(&mut editor, &mut s, Vec2::splat(0.6)); assert_ne!(s.selection().layer, Some(first));
}

/// QA 2026-11: after Enter, selecting another path layer and clicking made a third layer instead
/// of adding a point to the selected path.
#[test]
fn after_enter_a_click_adds_to_the_path_selected_since() {
    let mut s = session(); let mut editor = PenEditor::default();
    point(&mut editor, &mut s, Vec2::new(0.2, 0.2)); point(&mut editor, &mut s, Vec2::new(0.4, 0.2));
    let a = s.selection().layer.unwrap();
    editor.finish_path();
    point(&mut editor, &mut s, Vec2::new(0.2, 0.8)); point(&mut editor, &mut s, Vec2::new(0.4, 0.8));
    let b = s.selection().layer.unwrap();
    assert_ne!(a, b, "Enter, then a click: a new path");
    editor.finish_path();
    s.execute(Command::SelectLayer(Some(a))).unwrap();
    point(&mut editor, &mut s, Vec2::new(0.6, 0.2));
    assert_eq!(s.selection().layer, Some(a), "the click went to the selected path");
    assert_eq!(pen(&s).anchors.len(), 3);
    // New path chosen after selecting still starts another layer.
    editor.new_path(&s);
    point(&mut editor, &mut s, Vec2::new(0.6, 0.6));
    let c = s.selection().layer.unwrap();
    assert!(c != a && c != b, "New path makes a new layer");
    assert_eq!(pen(&s).anchors.len(), 1);
}

#[test]
fn several_selected_points_move_and_delete_together() {
    let mut s = session(); let mut editor = PenEditor::default();
    for p in [Vec2::new(0.2, 0.4), Vec2::new(0.5, 0.6), Vec2::new(0.8, 0.4), Vec2::new(0.8, 0.8)] { point(&mut editor, &mut s, p); }
    let ids: Vec<_> = pen(&s).anchors.iter().map(|a| a.id).collect();
    // Ctrl+A: every point, the last one the main point.
    editor.select_all(&s);
    assert_eq!(editor.selected_anchor(), Some(ids[3]));
    assert_eq!(editor.selected_anchors().len(), 4);
    // A rectangle around the first two replaces the selection; Shift adds the third.
    editor.select_points(&s, &ids[..2], false);
    assert_eq!(editor.selected_anchors(), vec![ids[1], ids[0]]);
    editor.select_points(&s, &ids[2..3], true);
    assert!(editor.is_selected(ids[0]) && editor.is_selected(ids[1]) && editor.is_selected(ids[2]) && !editor.is_selected(ids[3]));
    // Dragging one of them moves all three by the same amount, in one undo step.
    let count = s.history().entries().len();
    editor.begin(&s, Vec2::new(0.5, 0.6), Some(PenHit { anchor: ids[1], handle: Handle::Anchor })).unwrap();
    editor.drag_to(Vec2::new(0.55, 0.5), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let at: Vec<_> = pen(&s).anchors.iter().map(|a| a.position).collect();
    let near = |a: Vec2, b: Vec2| (a - b).length() < 1e-5;
    assert!(near(at[0], Vec2::new(0.25, 0.3)) && near(at[1], Vec2::new(0.55, 0.5)) && near(at[2], Vec2::new(0.85, 0.3)), "{at:?}");
    assert!(near(at[3], Vec2::new(0.8, 0.8)), "the unselected point stays");
    assert_eq!(s.history().entries().len(), count + 1);
    // Grabbing an unselected point selects only it.
    editor.begin(&s, Vec2::new(0.8, 0.8), Some(PenHit { anchor: ids[3], handle: Handle::Anchor })).unwrap();
    editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(editor.selected_anchors(), vec![ids[3]]);
    // Delete removes every selected point at once.
    editor.select_points(&s, &ids[..2], false);
    editor.delete_anchor(&s).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(pen(&s).anchors.iter().map(|a| a.id).collect::<Vec<_>>(), ids[2..].to_vec());
    assert!(editor.selected_anchors().is_empty());
}

#[test]
fn delete_smooth_and_corner_are_undoable_and_width_style_rerenders() {
    let mut s = session(); let mut editor = PenEditor::default();
    for p in [Vec2::new(0.2, 0.4), Vec2::new(0.5, 0.6), Vec2::new(0.8, 0.4)] { point(&mut editor, &mut s, p); }
    let last = pen(&s).anchors[2].id;
    editor.shape_point(&s, true).unwrap(); finish(&mut editor, &mut s); assert_ne!(pen(&s).anchors[2].incoming, Vec2::ZERO);
    editor.shape_point(&s, false).unwrap(); finish(&mut editor, &mut s); assert_eq!(pen(&s).anchors[2].incoming, Vec2::ZERO);
    editor.delete_anchor(&s).unwrap(); finish(&mut editor, &mut s); assert!(!pen(&s).anchors.iter().any(|a| a.id == last));
    s.execute(Command::Undo).unwrap(); assert!(pen(&s).anchors.iter().any(|a| a.id == last));
    let mut path = pen(&s).clone(); path.closed = true; path.radius = 0.1; path.opacity = 0.25;
    editor.set_path(&s, path.clone()).unwrap(); editor.release(&s).unwrap(); finish(&mut editor, &mut s); assert_eq!(pen(&s), &path);
}

#[test]
fn surface_placement_uses_uv_tile_wrapping_and_matches_surface_geometry() {
    let camera = Camera::perspective(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, Vec3::Y, 40.0, 0.05, 100.0, [800, 600]);
    let point = Vec3::new(0.25, 0.2, 1.0); let screen = camera.project(point).unwrap().truncate();
    let mut mesh = subcraft_mesh::primitives::cube(2.0); for uv in &mut mesh.uvs { *uv += Vec2::new(3.0, 2.0); }
    let mut s = Session::new(mesh, 128); let mut editor = PenEditor::default();
    editor.begin_surface(&mut s, &camera, screen, None).unwrap(); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let uv = pen(&s).anchors[0].position; assert!(uv.min_element() >= 0.0 && uv.max_element() <= 1.0);
    assert!(s.pen_uv_position(uv).unwrap().distance(point) < 0.1);
    assert_eq!(s.begin_stroke(), Err(subcraft_paint::PaintError::EditablePath));
}

#[test]
fn project_and_update_snapshot_keep_editable_points_and_channel_cache() {
    let mut s = session(); let mut editor = PenEditor::default(); point(&mut editor, &mut s, Vec2::new(0.2, 0.3)); point(&mut editor, &mut s, Vec2::new(0.8, 0.5));
    let layer = s.selection().layer.unwrap(); let path = pen(&s).clone();
    let file = std::env::temp_dir().join(format!("subcraft-pen-{}.subcraft", ObjectId::new()));
    s.snapshot().save(&file).unwrap(); let reopened = Session::open_project(&file).unwrap();
    assert_eq!(reopened.document(), s.document()); assert_eq!(pen(&reopened), &path);
    assert!(reopened.selected_texture_set().find(layer).is_some()); std::fs::remove_file(file).unwrap();
}

#[test]
fn rapid_points_keep_individual_undo_steps_and_undo_pending_only_removes_latest() {
    let mut s = session(); let mut editor = PenEditor::default();
    for x in [0.2, 0.5, 0.8] { editor.begin(&s, Vec2::new(x, 0.5), None).unwrap(); editor.release(&s).unwrap(); }
    assert_eq!(editor.preview(&s).unwrap().anchors.len(), 3); assert_eq!(s.history().entries().len(), 1);
    editor.undo_pending(&s); assert_eq!(editor.preview(&s).unwrap().anchors.len(), 2);
    finish(&mut editor, &mut s); assert_eq!(pen(&s).anchors.len(), 2); assert_eq!(s.history().entries().len(), 3);
    s.execute(Command::Undo).unwrap(); assert_eq!(pen(&s).anchors.len(), 1);
    s.execute(Command::Redo).unwrap(); assert_eq!(pen(&s).anchors.len(), 2);
}

#[test]
fn job_commit_preserves_renames_masks_and_folder_moves_made_while_it_runs() {
    let mut s = session(); let mut editor = PenEditor::default(); point(&mut editor, &mut s, Vec2::splat(0.4));
    let layer = s.selection().layer.unwrap(); let anchor = pen(&s).anchors[0].id;
    editor.begin(&s, Vec2::splat(0.4), Some(PenHit { anchor, handle: Handle::Anchor })).unwrap();
    editor.drag_to(Vec2::splat(0.6), false); editor.release(&s).unwrap();
    s.execute(Command::Rename { layer, name: "Detail curve".into() }).unwrap();
    s.execute(Command::AddMask { layer, white: true }).unwrap(); s.execute(Command::GroupLayer(layer)).unwrap();
    finish(&mut editor, &mut s);
    let saved = s.selected_texture_set().find(layer).unwrap(); assert_eq!(saved.name, "Detail curve"); assert!(saved.mask.is_some());
    assert!(s.selected_texture_set().location(layer).unwrap().parent.is_some());
    assert_eq!(pen(&s).anchors[0].position, Vec2::splat(0.6));
}

/// QA 2026-11: a resolution change resampled the raster of a pen path (text layers were drawn
/// again), so the path stayed blurred until its next edit.
#[test]
fn a_resolution_change_draws_the_path_again_instead_of_resampling_it() {
    let mut s = session(); let mut editor = PenEditor::default();
    point(&mut editor, &mut s, Vec2::new(0.2, 0.2)); point(&mut editor, &mut s, Vec2::new(0.8, 0.7));
    let path = pen(&s).clone();
    let steps = s.history().entries().len();
    s.execute(Command::SetResolution { texture_set: None, resolution: 512 }).unwrap();
    assert_eq!(s.history().entries().len(), steps + 1);
    assert_eq!(pen(&s), &path, "the path itself is unchanged");
    let mut raster = subcraft_paint::pen::PenRasterizer::new(&path, 512).unwrap();
    raster.run();
    let expected = raster.finish().unwrap();
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    assert!(!expected.is_empty());
    assert!(p.channels == expected, "the raster is the path drawn at 512");
}

/// QA 2026-11: a path layer pasted into a set of another resolution (and Paste layer content)
/// was resampled instead of drawn again, so it stayed blurred until its next edit.
#[test]
fn a_path_pasted_at_another_resolution_is_drawn_again() {
    let mut s = session(); let mut editor = PenEditor::default();
    point(&mut editor, &mut s, Vec2::new(0.2, 0.2)); point(&mut editor, &mut s, Vec2::new(0.8, 0.7));
    let path = pen(&s).clone();
    let source = s.selection().layer.unwrap();
    let clip = std::sync::Arc::new(s.copy_layers(&[source]).unwrap());
    s.execute(Command::SetResolution { texture_set: None, resolution: 512 }).unwrap();
    let mut raster = subcraft_paint::pen::PenRasterizer::new(&path, 512).unwrap();
    raster.run();
    let expected = raster.finish().unwrap();
    assert!(!expected.is_empty());
    s.execute(Command::PasteLayers(clip.clone())).unwrap();
    assert_ne!(s.selection().layer, Some(source));
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    assert!(p.channels == expected, "the pasted raster is the path drawn at 512");
    // Paste layer content onto a plain paint layer does the same.
    s.execute(Command::AddLayer(NewLayer::Paint)).unwrap();
    let target = s.selection().layer.unwrap();
    s.execute(Command::PasteLayerContent { layer: target, clip }).unwrap();
    let LayerContent::Paint(p) = &s.selected_texture_set().find(target).unwrap().content else { panic!() };
    assert!(p.channels == expected, "pasted content is the path drawn at 512");
}

#[test]
fn insert_on_the_curve_close_on_the_first_point_and_toggle_corner_smooth() {
    let mut s = session(); let mut editor = PenEditor::default();
    for p in [Vec2::new(0.2, 0.2), Vec2::new(0.8, 0.2), Vec2::new(0.8, 0.8)] { point(&mut editor, &mut s, p); }
    let before = pen(&s).polyline(0.001).unwrap();
    // A click on the middle of the first segment inserts a point there without changing the curve.
    editor.insert_point(&s, 0, 0.5).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(pen(&s).anchors.len(), 4);
    assert!((pen(&s).anchors[1].position - Vec2::new(0.5, 0.2)).length() < 1e-5);
    let after = pen(&s).polyline(0.001).unwrap();
    assert!(after.iter().all(|p| before.windows(2).any(|w| {
        let d = w[1] - w[0]; let t = if d.length_squared() > 0.0 { ((*p - w[0]).dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
        p.distance(w[0] + d * t) < 1e-3
    })), "same curve");
    // With the last point selected, a click on the first point closes the path.
    let (first, last) = (pen(&s).anchors[0].id, pen(&s).anchors[3].id);
    assert!(!editor.closes_on(&s, first), "the inserted point is selected, not the last one");
    editor.toggle_point(&s, last).unwrap(); finish(&mut editor, &mut s);
    assert!(pen(&s).is_smooth(last), "a corner becomes smooth");
    assert!(editor.closes_on(&s, first));
    editor.close_path(&s).unwrap(); finish(&mut editor, &mut s);
    assert!(pen(&s).closed);
    editor.toggle_point(&s, last).unwrap(); finish(&mut editor, &mut s);
    assert!(!pen(&s).is_smooth(last), "and back to a corner");
}

/// QA 2026-11: the tip resource of a stamped path was found by pointer only: after reopening
/// the project the brush tip is another copy of the same image, so each session added one more.
#[test]
fn the_stamp_tip_resource_is_reused_after_reopening() {
    let tips = subcraft_app::assets::alphas::builtin();
    let tip = tips.iter().find(|t| t.bitmap.is_some()).unwrap();
    let mut s = session();
    s.set_brush_alpha(tip);
    let id = s.brush_tip_resource().unwrap();
    assert_eq!(s.brush_tip_resource(), Some(id), "the same session reuses it");
    // As after a reopen: the store holds a loaded copy of the image, the brush the built-in one.
    let mut store = subcraft_doc::ResourceStore::default();
    let original = s.resources().get(id).unwrap();
    store.insert(subcraft_doc::Resource { id, name: original.name.clone(), kind: original.kind, bitmap: std::sync::Arc::new((*original.bitmap).clone()), source_path: None, encoded: None });
    let mut reopened = Session::from_parts(s.scene().mesh.as_ref().clone(), s.document().clone(), store, "reopened");
    reopened.set_brush_alpha(tip);
    let count = reopened.resources().len();
    assert_eq!(reopened.brush_tip_resource(), Some(id));
    assert_eq!(reopened.resources().len(), count, "no second copy");
}

#[test]
fn ctrl_scales_both_tangents_and_a_shift_click_point_stays_straight() {
    let mut s = session(); let mut editor = PenEditor::default();
    // Drag on creation: mirrored tangents of length 0.1.
    editor.begin(&s, Vec2::splat(0.5), None).unwrap(); editor.drag_to(Vec2::new(0.6, 0.5), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let id = pen(&s).anchors[0].id;
    assert!((pen(&s).anchors[0].outgoing - Vec2::new(0.1, 0.0)).length() < 1e-6 && (pen(&s).anchors[0].incoming + pen(&s).anchors[0].outgoing).length() < 1e-6);
    // Ctrl on the outgoing handle: drag it up and twice as long; the incoming one doubles too
    // and keeps pointing left.
    editor.begin(&s, Vec2::new(0.6, 0.5), Some(PenHit { anchor: id, handle: Handle::Outgoing })).unwrap();
    editor.drag_to_scaled(Vec2::new(0.5, 0.7), false, true); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let a = &pen(&s).anchors[0];
    assert!((a.outgoing - Vec2::new(0.0, 0.2)).length() < 1e-6);
    assert!((a.incoming - Vec2::new(-0.2, 0.0)).length() < 1e-6, "{:?}", a.incoming);
    // A Shift click: the new point gets no tangents even when the pointer is dragged.
    editor.begin(&s, Vec2::new(0.8, 0.5), None).unwrap(); editor.keep_new_point_straight();
    editor.drag_to(Vec2::new(0.9, 0.6), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let b = pen(&s).anchors.last().unwrap();
    assert_eq!((b.position, b.incoming, b.outgoing), (Vec2::new(0.8, 0.5), Vec2::ZERO, Vec2::ZERO));
    // Grabbing an existing handle is never made straight.
    editor.begin(&s, Vec2::new(0.5, 0.7), Some(PenHit { anchor: id, handle: Handle::Outgoing })).unwrap(); editor.keep_new_point_straight();
    editor.drag_to(Vec2::new(0.5, 0.6), false); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    assert!((pen(&s).anchors[0].outgoing - Vec2::new(0.0, 0.1)).length() < 1e-6);
}


/// The Pen tool's stitch choice: a new path is drawn as that stitch from its first point (it
/// used to be a plain line that had to be turned into a stitch afterwards in Properties).
#[test]
fn a_pen_style_draws_new_paths_as_stitches() {
    let mut s = session();
    let ts = s.selected_texture_set().id;
    if !s.channels().contains(&ChannelKind::Height) {
        s.execute(Command::AddChannel { texture_set: ts, kind: ChannelKind::Height }).unwrap();
    }
    let tips = subcraft_app::assets::alphas::builtin();
    let cross = subcraft_app::stitch::find("Stitch: Cross").unwrap();
    let mut editor = PenEditor::default();
    editor.style = Some(subcraft_app::stitch::style(&mut s, cross, &tips));
    let tip = editor.style.unwrap().tip.expect("the tip is a resource of the project");
    assert_eq!(s.resources().get(tip).unwrap().name, "Stitch Cross");
    assert_eq!(subcraft_app::stitch::style(&mut s, cross, &tips).tip, Some(tip), "choosing it again adds no second copy");
    point(&mut editor, &mut s, Vec2::new(0.2, 0.5));
    point(&mut editor, &mut s, Vec2::new(0.8, 0.5));
    let path = pen(&s).clone();
    assert_eq!(path.stamp, Some(subcraft_doc::PathStamp { alpha: Some(tip), spacing: cross.spacing, follow: true, alternate: 0.0, surface: true }));
    assert_eq!((path.radius, path.hardness, path.opacity), (cross.radius(), 1.0, 1.0), "the stitch's width, not the brush's");
    assert_eq!(path.values[&ChannelKind::Height], ChannelValue::scalar(cross.height));
    assert_eq!(path.values[&ChannelKind::BaseColor], ChannelValue::rgb(cross.color[0], cross.color[1], cross.color[2]), "thread colour, not the red brush");
    assert_eq!(s.selected_layer().unwrap().name, "Stitch: Cross");
    assert_eq!(subcraft_app::stitch::of_path(&path, Some("Stitch Cross")).map(|f| f.name), Some("Stitch: Cross"));
    // The raster is separate stitches with gaps, raised in Height: along the path some texels
    // are covered and some are not.
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    let height = &p.channels[&ChannelKind::Height];
    let row: Vec<f32> = (26..102).map(|x| height.get(x, 64)[1]).collect();
    assert!(row.iter().any(|&a| a > 0.5) && row.iter().any(|&a| a == 0.0), "stitches with gaps: {row:?}");
    // Without a style the next path is the brush's plain stroke again.
    editor.style = None;
    editor.new_path(&s);
    point(&mut editor, &mut s, Vec2::new(0.2, 0.8));
    assert_eq!(pen(&s).stamp, None);
    assert_eq!(pen(&s).values[&ChannelKind::BaseColor], ChannelValue::rgb(1.0, 0.0, 0.0));
    assert_eq!(s.selected_layer().unwrap().name, "Pen path");
}

/// A stitch drawn from one face of the cube to another (two UV islands) is painted on both
/// faces up to the edge between them: its stamps lie on the surface, not in UV space.
#[test]
fn a_stitched_path_continues_over_a_uv_seam() {
    let mesh = subcraft_mesh::primitives::cube(2.0);
    let bvh = subcraft_mesh::Bvh::build(&mesh);
    let uv_at = |from: Vec3, to: Vec3| {
        let hit = bvh.intersect(from, (to - from).normalize(), 0.0, 100.0).unwrap();
        mesh.interpolate(hit.tri as usize, hit.u, hit.v).uv
    };
    let mut s = Session::new(mesh.clone(), 256);
    let tips = subcraft_app::assets::alphas::builtin();
    let saddle = subcraft_app::stitch::find("Stitch: Saddle").unwrap();
    let mut editor = PenEditor::default();
    editor.style = Some(subcraft_app::stitch::style(&mut s, saddle, &tips));
    point(&mut editor, &mut s, uv_at(Vec3::new(0.0, -0.4, 5.0), Vec3::new(0.0, -0.4, 0.0)));
    point(&mut editor, &mut s, uv_at(Vec3::new(0.0, 5.0, -0.4), Vec3::new(0.0, 0.0, -0.4)));
    assert!(pen(&s).stamp.unwrap().surface, "stitches lie on the surface");
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    let color = &p.channels[&ChannelKind::BaseColor];
    // Coverage along the route on each face: up the front face at x = 0, back on the top face.
    let covered = |points: &mut dyn Iterator<Item = (Vec3, Vec3)>| {
        points.filter(|&(at, n)| {
            let uv = uv_at(at + n * 3.0, at);
            color.get(((uv.x * 256.0) as u32).min(255), ((uv.y * 256.0) as u32).min(255))[3] > 0.5
        }).count()
    };
    let front = covered(&mut (0..100).map(|k| (Vec3::new(0.0, -0.4 + 1.38 * k as f32 / 100.0, 1.0), Vec3::Z)));
    let top = covered(&mut (0..100).map(|k| (Vec3::new(0.0, 1.0, 0.98 - 1.38 * k as f32 / 100.0), Vec3::Y)));
    assert!(front > 40 && top > 40, "stitches on both faces: {front} and {top} of 100 samples");
    // Right up to the edge on both sides (the last 0.25 before it holds at least one stitch).
    let near_front = covered(&mut (0..40).map(|k| (Vec3::new(0.0, 0.73 + 0.25 * k as f32 / 40.0, 1.0), Vec3::Z)));
    let near_top = covered(&mut (0..40).map(|k| (Vec3::new(0.0, 1.0, 0.98 - 0.25 * k as f32 / 40.0), Vec3::Y)));
    assert!(near_front > 5 && near_top > 5, "near the edge: {near_front} and {near_top}");
    // The same path in UV space (as before) leaves the top face's part by the edge unpainted or
    // paints across other islands; here it only checks that turning the surface off changes the raster.
    let mut flat = pen(&s).clone();
    flat.stamp.as_mut().unwrap().surface = false;
    let before = color.clone();
    editor.set_path(&s, flat).unwrap(); editor.release(&s).unwrap(); finish(&mut editor, &mut s);
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    assert!(p.channels[&ChannelKind::BaseColor] != before);
}

/// Needle holes for a stitched path: a second path layer on the same points, at the stitch's
/// width and spacing, pressed in where the thread path has its gaps. The thread path stays
/// selected and unchanged, and the holes are one undo step.
#[test]
fn needle_holes_are_a_companion_path_in_the_gaps_of_the_stitches() {
    let mut s = Session::new(subcraft_mesh::primitives::plane(2.0, 2), 512);
    let ts = s.selected_texture_set().id;
    if !s.channels().contains(&ChannelKind::Height) {
        s.execute(Command::AddChannel { texture_set: ts, kind: ChannelKind::Height }).unwrap();
    }
    let tips = subcraft_app::assets::alphas::builtin();
    let straight = subcraft_app::stitch::find("Stitch: Straight").unwrap();
    assert!(subcraft_app::stitch::takes_holes(straight) && !subcraft_app::stitch::takes_holes(subcraft_app::stitch::find("Stitch: Cross").unwrap()));
    let mut editor = PenEditor::default();
    editor.style = Some(subcraft_app::stitch::style(&mut s, straight, &tips));
    point(&mut editor, &mut s, Vec2::new(0.2, 0.5));
    point(&mut editor, &mut s, Vec2::new(0.8, 0.5));
    let (thread_layer, thread) = (s.selection().layer.unwrap(), pen(&s).clone());
    let holes_style = subcraft_app::stitch::style(&mut s, subcraft_app::stitch::find("Stitch: Seam Holes").unwrap(), &tips);
    let channels = s.channels();
    let holes = subcraft_app::stitch::holes_path(&thread, holes_style, |k| channels.contains(&k));
    assert_eq!((holes.radius, holes.stamp.unwrap().spacing, holes.stamp.unwrap().surface), (thread.radius, thread.stamp.unwrap().spacing, true));
    assert!(holes.values[&ChannelKind::Height].0[0] < 0.0, "holes are pressed in");
    assert!(holes.anchors.iter().zip(&thread.anchors).all(|(a, b)| a.id != b.id && a.position == b.position));
    let steps = s.history().entries().len();
    editor.add_path_layer(&mut s, holes, "Stitch: Seam Holes").unwrap();
    assert_eq!(s.history().entries().len(), steps + 1);
    assert_eq!(s.selection().layer, Some(thread_layer), "the thread path stays selected");
    assert_eq!(pen(&s), &thread);
    let set = s.selected_texture_set();
    let hole_layer = set.layers.iter().find(|l| l.name == "Stitch: Seam Holes").expect("the holes layer");
    let (LayerContent::Paint(h), LayerContent::Paint(t)) = (&hole_layer.content, &set.find(thread_layer).unwrap().content) else { panic!() };
    // Along the line both exist, and the holes sit in the gaps: a hole only meets the thread
    // at its rim, where the thread's end goes into it.
    let (hole, thread_a) = (&h.channels[&ChannelKind::Height], &t.channels[&ChannelKind::Height]);
    let row: Vec<(bool, bool)> = (110..400).map(|x| (thread_a.get(x, 256)[1] > 0.5, hole.get(x, 256)[1] > 0.5)).collect();
    assert!(row.iter().any(|r| r.0) && row.iter().any(|r| r.1), "thread and holes are drawn");
    let (holes_n, both, open) = (row.iter().filter(|r| r.1).count(), row.iter().filter(|r| r.0 && r.1).count(), row.iter().filter(|r| r.1 && !r.0).count());
    assert!(both * 2 < holes_n && open * 3 > holes_n, "holes in the gaps: {holes_n} hole texels, {both} under thread, {open} open");
    s.execute(Command::Undo).unwrap();
    assert!(s.selected_texture_set().layers.iter().all(|l| l.name != "Stitch: Seam Holes"));
}

#[test]
fn delete_point_removes_that_point_as_one_undo_step() {
    // Issue #797: Alt+click on a point deletes it, whatever point was selected.
    let mut s = session(); let mut editor = PenEditor::default();
    for x in [0.2, 0.4, 0.6] { point(&mut editor, &mut s, Vec2::new(x, 0.5)); }
    let ids: Vec<_> = pen(&s).anchors.iter().map(|a| a.id).collect();
    let count = s.history().entries().len();
    editor.delete_point(&s, ids[1]).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(pen(&s).anchors.iter().map(|a| a.id).collect::<Vec<_>>(), vec![ids[0], ids[2]]);
    assert_eq!(s.history().entries().len(), count + 1);
    // A point of no path on screen does nothing.
    editor.delete_point(&s, ids[1]).unwrap();
    assert!(!editor.is_pending());
    s.execute(Command::Undo).unwrap(); assert_eq!(pen(&s).anchors.len(), 3);
}

#[test]
fn mirror_path_moves_every_point_to_its_mirror_image_on_the_model() {
    // Issue #796: the cube's faces are separate UV islands, so a UV-space mirror could not do it.
    let mut s = session(); let mut editor = PenEditor::default();
    let mut placed = Vec::new();
    // Three points on the -Z face, well right of the X mirror plane.
    let candidates: Vec<(Vec2, Vec3)> = (0..40).flat_map(|j| (0..40).map(move |i| Vec2::new((i as f32 + 0.5) / 40.0, (j as f32 + 0.5) / 40.0)))
        .filter_map(|uv| s.pen_uv_position(uv).map(|p| (uv, p))).filter(|(_, p)| p.z < -0.99 && p.x > 0.3 && p.y.abs() < 0.7).collect();
    for k in [0, candidates.len() / 2, candidates.len() - 1] {
        let (uv, p) = candidates[k];
        point(&mut editor, &mut s, uv); placed.push(p);
    }
    assert!(placed.len() >= 2, "need points away from the X plane: {placed:?}");
    let count = s.history().entries().len();
    editor.mirror_path(&s, 0).unwrap(); finish(&mut editor, &mut s);
    assert_eq!(s.history().entries().len(), count + 1, "one undo step");
    for (a, p) in pen(&s).anchors.iter().zip(&placed) {
        let q = s.pen_uv_position(a.position).expect("mirrored point on the model");
        let expected = Vec3::new(-p.x, p.y, p.z);
        assert!(q.distance(expected) < 0.05, "{p} mirrored to {q}, expected {expected}");
    }
    // Twice is the original path again; undo restores it too.
    s.execute(Command::Undo).unwrap();
    for (a, p) in pen(&s).anchors.iter().zip(&placed) { assert!(s.pen_uv_position(a.position).unwrap().distance(*p) < 1e-3); }
}
