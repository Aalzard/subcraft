//! Alpha lock on paint layers (issue #791): strokes recolour what the layer already covers and
//! never add or remove coverage; each channel is locked by its own coverage.

use glam::{Vec2, Vec3};
use subcraft_app::{Command, Session};
use subcraft_core::{ChannelKind, ChannelValue};
use subcraft_doc::LayerContent;
use subcraft_paint::{BrushMaterial, Camera};

const RES: u32 = 64;

fn camera() -> Camera {
    Camera::orthographic(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, Vec3::Y, 1.3, 0.01, 20.0, [512, 512])
}

fn stroke(s: &mut Session, from: Vec2, to: Vec2) {
    s.brush.settings.size = 8.0;
    s.brush.settings.hardness = 1.0;
    s.begin_stroke().unwrap();
    for i in 0..=24 {
        s.stroke_to(&camera(), from + (to - from) * (i as f32 / 24.0), false).unwrap();
    }
    s.end_stroke();
}

fn channel(s: &Session, kind: ChannelKind) -> Option<subcraft_image::TiledImage> {
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!("paint layer") };
    p.channels.get(&kind).cloned()
}

fn texels(img: &subcraft_image::TiledImage) -> Vec<[f32; 4]> {
    (0..RES).flat_map(|y| (0..RES).map(move |x| (x, y))).map(|(x, y)| img.get(x, y)).collect()
}

#[test]
fn alpha_locked_strokes_recolor_only_what_each_channel_covers() {
    let mut s = Session::new(subcraft_mesh::primitives::cube(2.0), RES);
    let layer = s.selection().layer.unwrap();
    // A red horizontal line painted in Base Color only.
    s.brush.material = BrushMaterial::with(&[(ChannelKind::BaseColor, ChannelValue::rgb(1.0, 0.0, 0.0))]);
    stroke(&mut s, Vec2::new(150.0, 256.0), Vec2::new(360.0, 256.0));
    let before = texels(&channel(&s, ChannelKind::BaseColor).unwrap());
    s.execute(Command::SetAlphaLock { layers: vec![layer], locked: true }).unwrap();
    assert_eq!(s.history().entries().last().unwrap().label, "Lock Alpha");
    // A blue vertical line in Base Color and Roughness across it.
    s.brush.material = BrushMaterial::with(&[(ChannelKind::BaseColor, ChannelValue::rgb(0.0, 0.0, 1.0)), (ChannelKind::Roughness, ChannelValue::scalar(0.9))]);
    stroke(&mut s, Vec2::new(256.0, 150.0), Vec2::new(256.0, 360.0));
    let after = texels(&channel(&s, ChannelKind::BaseColor).unwrap());
    let mut recolored = 0;
    for (b, a) in before.iter().zip(&after) {
        assert_eq!(a[3], b[3], "coverage never changes under the lock");
        if b[3] > 0.0 && a[2] > 0.9 { recolored += 1; }
    }
    assert!(recolored > 0, "the crossing turned blue");
    assert!(after.iter().any(|a| a[3] > 0.0 && a[0] > 0.9), "the rest of the red line is untouched");
    // Roughness covered nothing before, so the lock keeps it empty.
    assert!(channel(&s, ChannelKind::Roughness).is_none_or(|r| texels(&r).iter().all(|t| t[1] == 0.0)));
    // Unlocked, the same stroke adds coverage.
    s.execute(Command::SetAlphaLock { layers: vec![layer], locked: false }).unwrap();
    stroke(&mut s, Vec2::new(256.0, 150.0), Vec2::new(256.0, 360.0));
    let covered = |img: &subcraft_image::TiledImage| texels(img).iter().filter(|t| t[3] > 0.0).count();
    assert!(covered(&channel(&s, ChannelKind::BaseColor).unwrap()) > before.iter().filter(|t| t[3] > 0.0).count());
    // The lock is one undo step.
    s.execute(Command::Undo).unwrap();
    s.execute(Command::Undo).unwrap();
    let LayerContent::Paint(p) = &s.selected_layer().unwrap().content else { panic!() };
    assert!(p.alpha_lock);
}
