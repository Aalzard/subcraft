//! #775: Solo mode shows only the selected layer in the viewports, follows the selection, and
//! never changes the document's layer visibility.

use subcraft_app::{Command, NewLayer, Session};
use subcraft_core::{ChannelKind, ChannelValue};
use subcraft_doc::{FillChannel, FillSource};
use subcraft_mesh::primitives;

fn fill(s: &mut Session, rgb: [f32; 3]) -> subcraft_core::LayerId {
    s.execute(Command::AddLayer(NewLayer::Fill)).unwrap();
    let layer = s.selection().layer.unwrap();
    s.execute(Command::SetFillChannel { layer, channel: ChannelKind::BaseColor, fill: FillChannel::new(FillSource::uniform(ChannelValue::rgb(rgb[0], rgb[1], rgb[2]))) }).unwrap();
    layer
}

fn shown(s: &mut Session) -> [f32; 3] {
    s.update_composites();
    let ts = s.selection().texture_set;
    let p = s.composite(ts).unwrap().channel(ChannelKind::BaseColor).unwrap().get(16, 16);
    [p[0], p[1], p[2]]
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 0.02)
}

#[test]
fn solo_shows_the_selected_layer_follows_selection_and_leaves_visibility_alone() {
    let mut s = Session::new(primitives::plane(2.0, 2), 64);
    let red = fill(&mut s, [1.0, 0.0, 0.0]);
    let green = fill(&mut s, [0.0, 1.0, 0.0]);
    let blue = fill(&mut s, [0.0, 0.0, 1.0]);
    // Green hidden by the user.
    s.execute(Command::SetVisible { layer: green, visible: false }).unwrap();
    assert!(near(shown(&mut s), [0.0, 0.0, 1.0]), "blue on top");
    let doc = s.document().clone();
    let entries = s.history().entries().len();

    s.execute(Command::SelectLayer(Some(red))).unwrap();
    s.execute(Command::SetSolo(true)).unwrap();
    assert!(s.solo());
    assert!(near(shown(&mut s), [1.0, 0.0, 0.0]), "only red: {:?}", shown(&mut s));
    // Selecting another layer moves the solo, even onto a hidden layer.
    s.execute(Command::SelectLayer(Some(green))).unwrap();
    assert!(near(shown(&mut s), [0.0, 1.0, 0.0]), "the hidden green, alone");
    assert!(!s.composites_pending(), "a solo view is not recomposited every frame");
    // The document and history never changed.
    assert_eq!(s.document(), &doc);
    assert_eq!(s.history().entries().len(), entries);
    // Off: back to the user's visibility (green still hidden).
    s.execute(Command::SetSolo(false)).unwrap();
    assert!(near(shown(&mut s), [0.0, 0.0, 1.0]));
    assert!(!s.selected_texture_set().find(green).unwrap().visible);
    let _ = blue;
}

#[test]
fn soloing_a_folder_shows_its_children_as_they_are() {
    let mut s = Session::new(primitives::plane(2.0, 2), 64);
    let red = fill(&mut s, [1.0, 0.0, 0.0]);
    let green = fill(&mut s, [0.0, 1.0, 0.0]);
    s.execute(Command::GroupLayers(vec![red])).unwrap();
    let ts = s.selected_texture_set();
    let folder = ts.layers.iter().find(|l| l.id != green && ts.is_descendant_or_self(red, l.id)).unwrap().id;
    s.execute(Command::SetVisible { layer: folder, visible: false }).unwrap();
    s.execute(Command::SelectLayer(Some(folder))).unwrap();
    s.execute(Command::SetSolo(true)).unwrap();
    assert!(near(shown(&mut s), [1.0, 0.0, 0.0]), "the hidden folder's red, without green on top");
    // Soloing the child inside the folder: the folder shows too.
    s.execute(Command::SelectLayer(Some(red))).unwrap();
    assert!(near(shown(&mut s), [1.0, 0.0, 0.0]));
}

#[test]
fn exporting_ends_solo() {
    let mut s = Session::new(primitives::plane(2.0, 2), 64);
    fill(&mut s, [1.0, 0.0, 0.0]);
    s.execute(Command::SetSolo(true)).unwrap();
    let _ = s.export_plan(&subcraft_export::ExportSettings::default());
    assert!(!s.solo(), "exports write the real stack");
}
