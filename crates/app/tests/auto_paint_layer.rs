//! Settings > General > Add a paint layer when the selected layer can't be painted.
use glam::{Vec2, Vec3};
use subcraft_app::{Camera, Command, NewLayer, Session};
use subcraft_mesh::primitives;
use subcraft_paint::{PaintError, StrokeMode};

fn fill_selected() -> Session {
    let mut s = Session::new(primitives::cube(2.0), 64);
    s.execute(Command::AddLayer(NewLayer::Fill)).unwrap();
    s
}

fn camera() -> Camera {
    Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 100.0, [512, 512])
}

#[test]
fn on_by_default_a_stroke_adds_a_paint_layer() {
    let mut s = fill_selected();
    let layers = s.selected_texture_set().layers.len();
    assert!(s.auto_paint_layer);
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), None);
    assert!(s.ensure_paint_layer().is_some());
    assert_eq!(s.selected_texture_set().layers.len(), layers + 1);
}

#[test]
fn off_every_brush_is_refused_and_leaves_no_trace() {
    let mut s = fill_selected();
    s.auto_paint_layer = false;
    s.set_clone_source(&camera(), Vec2::new(256.0, 256.0));
    let before = s.document().clone();
    let steps = s.history().entries().len();
    for mode in [StrokeMode::Paint, StrokeMode::Smudge, StrokeMode::Clone, StrokeMode::Erase] {
        s.brush.mode = mode;
        assert_eq!(s.stroke_blocker(mode), Some(PaintError::NotAPaintLayer), "{mode:?}: the cursor says why");
        assert_eq!(s.ensure_paint_layer(), None, "{mode:?}");
        assert_eq!(s.begin_stroke(), Err(PaintError::NotAPaintLayer), "{mode:?}");
        assert_eq!(s.begin_uv_stroke(None), Err(PaintError::NotAPaintLayer), "{mode:?} in the 2D view");
    }
    assert_eq!(s.document(), &before);
    assert_eq!(s.history().entries().len(), steps);
}

#[test]
fn off_a_paint_layer_still_paints() {
    let mut s = Session::new(primitives::cube(2.0), 64);
    s.auto_paint_layer = false;
    s.execute(Command::AddLayer(NewLayer::Paint)).unwrap();
    let layers = s.selected_texture_set().layers.len();
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), None);
    assert_eq!(s.ensure_paint_layer(), None);
    s.begin_stroke().unwrap();
    assert!(!s.stroke_to(&camera(), Vec2::new(256.0, 256.0), false).unwrap().is_empty());
    s.end_stroke();
    assert_eq!(s.selected_texture_set().layers.len(), layers);
}
