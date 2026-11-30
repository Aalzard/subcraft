//! #776: hidden layers, and layers inside a hidden folder, take no strokes.

use glam::{Vec2, Vec3};
use subcraft_app::{Camera, Command, NewLayer, Session};
use subcraft_mesh::primitives;
use subcraft_paint::{PaintError, PaintTarget, PolygonFillMode, StrokeMode};

fn camera() -> Camera {
    Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 100.0, [512, 512])
}

#[test]
fn a_hidden_paint_layer_refuses_strokes_and_fills_until_shown() {
    let mut s = Session::new(primitives::cube(2.0), 64);
    s.execute(Command::AddLayer(NewLayer::Paint)).unwrap();
    let layer = s.selected_layer().unwrap().id;
    s.execute(Command::SetVisible { layer, visible: false }).unwrap();
    let (doc, entries) = (s.document().clone(), s.history().entries().len());
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), Some(PaintError::LayerHidden), "the cursor says why");
    assert_eq!(s.stroke_blocker(StrokeMode::Erase), Some(PaintError::LayerHidden));
    assert_eq!(s.begin_stroke(), Err(PaintError::LayerHidden));
    assert_eq!(s.polygon_fill_box(&camera(), Vec2::new(100.0, 100.0), Vec2::new(400.0, 400.0), PolygonFillMode::Polygon, true), Err(PaintError::LayerHidden));
    assert_eq!(s.ensure_paint_layer(), None, "no new layer grows next to the hidden one");
    assert_eq!(s.document(), &doc, "nothing changed");
    assert_eq!(s.history().entries().len(), entries);
    // Its mask is refused too.
    s.execute(Command::AddMask { layer, white: true }).unwrap();
    s.brush.target = PaintTarget::MaskBase;
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), Some(PaintError::LayerHidden));
    s.brush.target = PaintTarget::Content;
    // Shown again: painting works.
    s.execute(Command::SetVisible { layer, visible: true }).unwrap();
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), None);
    assert!(!s.polygon_fill_box(&camera(), Vec2::new(100.0, 100.0), Vec2::new(400.0, 400.0), PolygonFillMode::Polygon, true).unwrap().is_empty());
}

#[test]
fn a_layer_inside_a_hidden_folder_refuses_strokes() {
    let mut s = Session::new(primitives::cube(2.0), 64);
    s.execute(Command::AddLayer(NewLayer::Paint)).unwrap();
    let layer = s.selected_layer().unwrap().id;
    s.execute(Command::GroupLayers(vec![layer])).unwrap();
    let ts = s.selected_texture_set();
    let folder = ts.layers.iter().find(|l| ts.is_descendant_or_self(layer, l.id) && l.id != layer).expect("the new folder").id;
    s.execute(Command::SetVisible { layer: folder, visible: false }).unwrap();
    s.execute(Command::SelectLayer(Some(layer))).ok();
    assert_eq!(s.selection().layer, Some(layer));
    assert!(s.selected_layer().unwrap().visible, "the layer's own eye is open");
    assert!(!s.selected_texture_set().is_shown(layer));
    assert_eq!(s.begin_stroke(), Err(PaintError::LayerHidden));
    s.execute(Command::SetVisible { layer: folder, visible: true }).unwrap();
    assert!(s.selected_texture_set().is_shown(layer));
    assert_eq!(s.stroke_blocker(StrokeMode::Paint), None);
}
