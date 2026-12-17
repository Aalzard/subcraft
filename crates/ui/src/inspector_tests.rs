//! Exercise the actual dock, layer rows and inspectors with pointer input.
use super::*;
use egui::{Event, Pos2, Rect};
use subcraft_core::LayerId;

fn setup() -> (SubcraftApp, egui::Context, [LayerId; 3]) {
    let mut session = Session::new(subcraft_mesh::primitives::cube(2.0), 64);
    let paint = session.selection().layer.unwrap();
    let mut ids = [paint; 3];
    for (index, (name, color)) in [
        ("Blue fill", ChannelValue::rgb(0.0, 0.0, 1.0)),
        ("Red fill", ChannelValue::rgb(1.0, 0.0, 0.0)),
    ]
    .into_iter()
    .enumerate()
    {
        session.execute(Command::AddLayer(NewLayer::Fill)).unwrap();
        let id = session.selection().layer.unwrap();
        ids[index + 1] = id;
        session
            .execute(Command::Rename {
                layer: id,
                name: name.into(),
            })
            .unwrap();
        session
            .execute(Command::SetFillChannel {
                layer: id,
                channel: ChannelKind::BaseColor,
                fill: FillChannel::new(FillSource::uniform(color)),
            })
            .unwrap();
    }
    session.execute(Command::SelectLayer(Some(paint))).unwrap();
    session.execute(Command::Seal).unwrap();
    let mut dock = legacy_layout();
    dock.set_active_tab(dock.find_tab(&Tab::Brush).unwrap())
        .unwrap();
    let app = SubcraftApp {
        inspector_selection: Some(InspectorSelection::current(&session)),
        state: UiState::new(session, None),
        dock,
        frames: 0,
        screenshot: None,
        screenshot_requested: false,
        pending_now: None,
        active_tabs: HashSet::new(),
        test_crash: false, popped_dock: None,
        profile: None,
        view_profile: None, launch_theme: None,
    };
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    (app, ctx, ids)
}

fn frame(app: &mut SubcraftApp, ctx: &egui::Context, events: Vec<Event>) -> egui::FullOutput {
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1300.0))),
            events,
            ..Default::default()
        },
        |ui| app.workspace(ui),
    );
    out.textures_delta.clear();
    out
}

#[test]
fn narrow_shelf_and_layer_footers_fit_the_real_dock_without_outer_scrolling() {
    let (mut app, ctx, _) = setup();
    app.dock = DockState::new(vec![Tab::Shelf]);
    app.dock.main_surface_mut().split_right(NodeIndex::root(), 0.25, vec![Tab::Layers]);
    app.state.shelf.tab = crate::panels::shelf::ShelfTab::NormalMaps;
    let out = settle(&mut app, &ctx);
    let footers: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
        // Layers: the "Preview size" slider; Assets: Painter's size menu (Medium by default).
        egui::Shape::Text(t) if t.galley.text() == "Preview size" || t.galley.text().ends_with("  Medium") => Some((s.clip_rect, Rect::from_min_size(t.pos, t.galley.size()))),
        _ => None,
    }).collect();
    assert_eq!(footers.len(), 2);
    for (clip, rect) in footers {
        assert!(rect.top() > 1030.0 && clip.contains_rect(rect), "footer must remain visible at the bottom of its dock: {rect:?}");
    }
    for shape in &out.shapes {
        if let egui::Shape::Rect(r) = &shape.shape
            && r.stroke.width > 0.0 && (r.rect.width()-88.0).abs() < 0.01 && (r.rect.height()-88.0).abs() < 0.01 {
            assert!(r.rect.left() >= shape.clip_rect.left()-1.0 && r.rect.right() <= shape.clip_rect.right()+1.0, "asset should wrap inside the actual dock: {:?}", r.rect);
        }
    }
}

fn settle(app: &mut SubcraftApp, ctx: &egui::Context) -> egui::FullOutput {
    for _ in 0..3 {
        frame(app, ctx, vec![]);
    }
    frame(app, ctx, vec![])
}

fn text(out: &egui::FullOutput, label: &str) -> Option<Pos2> {
    // Popups paint last; their Paint/Fill entries can match a layer's type subtitle.
    out.shapes.iter().rev().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos + t.galley.size() * 0.5),
        _ => None,
    })
}

fn click_text(app: &mut SubcraftApp, ctx: &egui::Context, label: &str) {
    let out = settle(app, ctx);
    let pos = text(&out, label).unwrap_or_else(|| panic!("missing visible control: {label}"));
    click_at(app, ctx, pos);
}

fn click_at(app: &mut SubcraftApp, ctx: &egui::Context, pos: Pos2) {
    for pressed in [true, false] {
        frame(
            app,
            ctx,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

fn active(app: &SubcraftApp, tab: Tab) -> bool {
    let path = app.dock.find_tab(&tab).unwrap();
    app.dock[path.surface][path.node].get_leaf().unwrap().active == path.tab
}

#[test]
fn clicking_paint_fill_and_another_fill_reveals_the_selected_layers_controls() {
    let (mut app, ctx, [paint, blue, red]) = setup();
    let before = app.state.session.document().clone();
    let history = app.state.session.history().entries().len();
    assert!(active(&app, Tab::Brush));
    click_text(&mut app, &ctx, "Red fill");
    assert_eq!(app.state.session.selection().layer, Some(red));
    assert!(active(&app, Tab::Properties));
    let out = settle(&mut app, &ctx);
    assert!(text(&out, "Projection").is_some());
    assert!(text(&out, "Paint whole material…").is_none());
    click_text(&mut app, &ctx, "Blue fill");
    assert_eq!(app.state.session.selection().layer, Some(blue));
    assert!(active(&app, Tab::Properties));
    assert_eq!(app.state.rename.as_ref().map(|(id, _)| *id), Some(blue));
    click_text(&mut app, &ctx, "Layer 1");
    assert_eq!(app.state.session.selection().layer, Some(paint));
    assert!(active(&app, Tab::Brush));
    let out = settle(&mut app, &ctx);
    assert!(text(&out, "PAINT TARGET").is_some());
    assert!(text(&out, "Projection").is_none());
    assert_eq!(app.state.session.document(), &before);
    assert_eq!(app.state.session.history().entries().len(), history);
}

/// The Properties name field kept its buffer while the layer was renamed elsewhere (Undo, the
/// Layers panel), showing the old name and pushing it back as a new rename on the next focus change.
#[test]
fn properties_name_field_follows_a_rename_made_elsewhere() {
    let (mut app, ctx, [_, blue, _]) = setup();
    click_text(&mut app, &ctx, "Blue fill");
    // The click switches to the Properties tab; its name field is drawn on the next frame.
    settle(&mut app, &ctx);
    assert_eq!(app.state.rename.as_ref().map(|(id, s)| (*id, s.as_str())), Some((blue, "Blue fill")));
    app.state.session.execute(Command::Rename { layer: blue, name: "Azure".into() }).unwrap();
    settle(&mut app, &ctx);
    assert_eq!(app.state.rename.as_ref().map(|(_, s)| s.as_str()), Some("Azure"));
    let history = app.state.session.history().entries().len();
    app.state.session.execute(Command::Undo).unwrap();
    settle(&mut app, &ctx);
    assert_eq!(app.state.rename.as_ref().map(|(_, s)| s.as_str()), Some("Blue fill"));
    assert_eq!(app.state.session.selected_layer().unwrap().name, "Blue fill");
    assert_eq!(app.state.session.history().entries().len(), history, "no rename was pushed by the field");
}

fn assert_color(app: &mut SubcraftApp, expected: [f32; 3]) {
    app.state.session.update_composites();
    let image = app
        .state
        .session
        .composite(app.state.session.selection().texture_set)
        .unwrap()
        .channel(ChannelKind::BaseColor)
        .unwrap();
    for y in 0..64 {
        for x in 0..64 {
            let pixel = image.get(x, y);
            for i in 0..3 {
                assert!(
                    (pixel[i] - expected[i]).abs() < 0.001,
                    "pixel ({x},{y}): {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn fill_controls_edit_only_the_selected_fill_with_numeric_output_and_one_undo() {
    let (mut app, ctx, [paint, blue, red]) = setup();
    let other_fill = app
        .state
        .session
        .selected_texture_set()
        .find(blue)
        .unwrap()
        .clone();
    let paint_layer = app
        .state
        .session
        .selected_texture_set()
        .find(paint)
        .unwrap()
        .clone();
    click_text(&mut app, &ctx, "Red fill");
    let brush = app.state.session.brush.material.clone();
    assert_color(&mut app, [1.0, 0.0, 0.0]);
    let history = app.state.session.history().entries().len();
    let out = settle(&mut app, &ctx);
    let path = app.dock.find_tab(&Tab::Properties).unwrap();
    let bounds = app.dock[path.surface][path.node]
        .get_leaf()
        .unwrap()
        .viewport;
    let toggle = out
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(t) if t.galley.text() == "color" && bounds.contains(t.pos) => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("selected fill's Base Color toggle");
    click_at(&mut app, &ctx, toggle);
    assert_eq!(app.state.session.selection().layer, Some(red));
    assert_color(&mut app, [0.0, 0.0, 1.0]);
    assert_eq!(app.state.session.history().entries().len(), history + 1);
    assert_eq!(
        app.state.session.selected_texture_set().find(blue).unwrap(),
        &other_fill
    );
    assert_eq!(
        app.state
            .session
            .selected_texture_set()
            .find(paint)
            .unwrap(),
        &paint_layer
    );
    assert_eq!(app.state.session.brush.material, brush);
    app.state.session.execute(Command::Undo).unwrap();
    assert_color(&mut app, [1.0, 0.0, 0.0]);
    app.state.session.execute(Command::Redo).unwrap();
    assert_color(&mut app, [0.0, 0.0, 1.0]);
}

#[test]
fn manual_tabs_persist_until_selection_changes_in_a_rearranged_dock() {
    let (mut app, _ctx, [paint, blue, _red]) = setup();
    app.dock = DockState::new(vec![Tab::Brush, Tab::Viewport, Tab::Properties]);
    app.state
        .session
        .execute(Command::SelectLayer(Some(blue)))
        .unwrap();
    assert!(app.follow_layer_selection());
    assert!(active(&app, Tab::Properties));
    app.dock
        .set_active_tab(app.dock.find_tab(&Tab::Brush).unwrap())
        .unwrap();
    for _ in 0..3 {
        assert!(!app.follow_layer_selection());
    }
    assert!(
        active(&app, Tab::Brush),
        "explicit Brush tab remains available for mask painting"
    );
    app.state
        .session
        .execute(Command::SelectLayer(Some(paint)))
        .unwrap();
    app.follow_layer_selection();
    app.dock
        .set_active_tab(app.dock.find_tab(&Tab::Properties).unwrap())
        .unwrap();
    assert!(!app.follow_layer_selection());
    assert!(
        active(&app, Tab::Properties),
        "paint-layer mask/part properties remain accessible"
    );
    app.state
        .session
        .execute(Command::SelectLayer(None))
        .unwrap();
    app.follow_layer_selection();
    assert!(active(&app, Tab::Properties));
    app.state
        .session
        .execute(Command::AddLayer(NewLayer::Folder))
        .unwrap();
    app.follow_layer_selection();
    assert!(active(&app, Tab::Properties));
    app.state
        .session
        .execute(Command::DeleteLayer(
            app.state.session.selection().layer.unwrap(),
        ))
        .unwrap();
    app.follow_layer_selection();
    app.state
        .set_session(Session::new(subcraft_mesh::primitives::cube(1.0), 64));
    app.follow_layer_selection();
    assert!(active(&app, Tab::Brush));
}

fn thumbnail(app: &mut SubcraftApp, ctx: &egui::Context, name: &str, mask: bool) -> Pos2 {
    let out = settle(app, ctx);
    let row = text(&out, name).unwrap();
    let mut squares: Vec<_> = out
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Rect(r)
                if (r.rect.width() - crate::theme::LAYER_THUMB_SIZE).abs() < 0.01
                    && (r.rect.height() - crate::theme::LAYER_THUMB_SIZE).abs() < 0.01
                    && r.stroke.width > 0.0
                    && (r.rect.center().y - row.y).abs() < 14.0 =>
            {
                Some(r.rect.center())
            }
            _ => None,
        })
        .collect();
    squares.sort_by(|a, b| a.x.total_cmp(&b.x));
    assert_eq!(
        squares.len(),
        2,
        "content and mask are distinct square controls"
    );
    squares[usize::from(mask)]
}

fn click_modified(
    app: &mut SubcraftApp,
    ctx: &egui::Context,
    pos: Pos2,
    modifiers: egui::Modifiers,
) {
    for pressed in [true, false] {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1300.0))),
                events: vec![
                    Event::ModifiersChanged(modifiers),
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers,
                    },
                ],
                ..Default::default()
            },
            |ui| app.workspace(ui),
        );
        out.textures_delta.clear();
    }
    frame(app, ctx, vec![Event::ModifiersChanged(Default::default())]);
}

#[test]
fn adjacent_thumbnails_select_distinct_domains_and_paint_masks_open_their_own_inspector() {
    let (mut app, ctx, [paint, _, red]) = setup();
    for layer in [paint, red] {
        app.state
            .session
            .execute(Command::AddMask { layer, white: true })
            .unwrap();
    }
    let before = app.state.session.document().clone();
    let history = app.state.session.history().entries().len();
    for (name, layer) in [("Red fill", red), ("Layer 1", paint)] {
        let mask = thumbnail(&mut app, &ctx, name, true);
        click_at(&mut app, &ctx, mask);
        assert_eq!(app.state.session.selection().layer, Some(layer));
        assert_eq!(
            app.state.session.layer_target(),
            subcraft_app::LayerTarget::Mask
        );
        assert!(active(&app, Tab::Properties));
        let out = settle(&mut app, &ctx);
        assert!(text(&out, "Paint value").is_some());
        assert!(text(&out, "Projection").is_none());
        let content = thumbnail(&mut app, &ctx, name, false);
        click_at(&mut app, &ctx, content);
        assert_eq!(
            app.state.session.layer_target(),
            subcraft_app::LayerTarget::Content
        );
        assert!(active(
            &app,
            if layer == paint {
                Tab::Brush
            } else {
                Tab::Properties
            }
        ));
    }
    assert_eq!(app.state.session.document(), &before);
    assert_eq!(app.state.session.history().entries().len(), history);
}

#[test]
fn mask_thumbnail_shortcuts_and_properties_dispatch_undoable_mask_actions() {
    let (mut app, ctx, [paint, _, red]) = setup();
    app.state
        .session
        .execute(Command::AddMask {
            layer: red,
            white: true,
        })
        .unwrap();
    let before = app.state.session.history().entries().len();
    let at = thumbnail(&mut app, &ctx, "Red fill", true);
    click_modified(
        &mut app,
        &ctx,
        at,
        egui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    assert!(
        !app.state
            .session
            .selected_texture_set()
            .find(red)
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .enabled
    );
    assert_eq!(app.state.session.selection().layer, Some(paint));
    assert_eq!(app.state.session.history().entries().len(), before + 1);
    let at = thumbnail(&mut app, &ctx, "Red fill", true);
    click_modified(
        &mut app,
        &ctx,
        at,
        egui::Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    // Alt+click shows the mask alone in the viewport.
    assert_eq!(app.state.mask_view.as_ref().map(|v| v.layer), Some(red));
    assert_eq!(
        app.state.session.layer_target(),
        subcraft_app::LayerTarget::Mask
    );
    click_text(&mut app, &ctx, "Copy");
    assert!(app.state.session.can_paste_mask());
    let history = app.state.session.history().entries().len();
    click_text(&mut app, &ctx, "Invert");
    assert_eq!(app.state.session.history().entries().len(), history + 1);
    let mask = app
        .state
        .session
        .selected_layer()
        .unwrap()
        .mask
        .as_ref()
        .unwrap();
    assert_eq!(
        mask.base.get(0, 0)[0],
        1.0,
        "inversion must preserve authored pixels"
    );
    assert_eq!(mask.effects.len(), 1);
    click_text(&mut app, &ctx, "Remove mask");
    assert!(app.state.session.selected_layer().unwrap().mask.is_none());
    assert_eq!(
        app.state.session.layer_target(),
        subcraft_app::LayerTarget::Content
    );
    app.state.session.execute(Command::Undo).unwrap();
    assert_eq!(
        app.state
            .session
            .selected_layer()
            .unwrap()
            .mask
            .as_ref()
            .unwrap()
            .effects
            .len(),
        1
    );
}

#[test]
fn effect_rows_add_select_edit_and_route_paint_effects_to_the_brush() {
    let (mut app, ctx, [_, _, red]) = setup();
    // Exercise every channel row in a full-height inspector; the default workspace split
    // legitimately scrolls long effect properties. Dock placement is tested separately.
    app.dock = DockState::new(vec![Tab::Layers]);
    app.dock.main_surface_mut().split_right(NodeIndex::root(), 0.65, vec![Tab::Properties, Tab::Brush]);
    click_text(&mut app, &ctx, "Red fill");
    assert!(active(&app, Tab::Properties));
    let history = app.state.session.history().entries().len();
    let out = settle(&mut app, &ctx);
    assert!(text(&out, "Content effects").is_some(), "the selected layer shows its content stack");
    click_text(&mut app, &ctx, &format!("{} Add", icons::PLUS));
    click_text(&mut app, &ctx, &format!("{}  Add levels", icons::SLIDERS));
    let layer = app.state.session.selected_layer().unwrap().clone();
    assert_eq!(layer.id, red);
    assert_eq!(layer.content_effects.len(), 1);
    let levels = layer.content_effects[0].id;
    assert_eq!(app.state.session.selected_effect(), Some(levels));
    assert_eq!(app.state.session.history().entries().len(), history + 1);
    // The effect's own Properties replace the fill material controls.
    assert!(active(&app, Tab::Properties));
    let out = settle(&mut app, &ctx);
    assert!(text(&out, "BLENDING PER CHANNEL").is_some());
    assert!(text(&out, "Projection").is_none());
    assert!(text(&out, "Levels (Base Color)").is_some(), "nested row under the layer");
    // Per-channel opacity sliders and their values fit inside the inspector (not past the edge).
    // egui picks numeric precision from slider width (1.00 / 1.000 are the same value).
    let values = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().parse::<f32>() == Ok(1.0))).count();
    let inside = out.shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().parse::<f32>() == Ok(1.0) && t.pos.x + t.galley.size().x <= 1600.0 && s.clip_rect.contains(t.pos))).count();
    assert!(values >= 4 && inside == values, "{inside} of {values} opacity values visible");
    click_text(&mut app, &ctx, "Visible");
    assert!(!app.state.session.selected_layer().unwrap().content_effects[0].visible);
    assert_eq!(app.state.session.history().entries().len(), history + 2);
    // Back to the layer, then select the effect again from its row.
    click_text(&mut app, &ctx, "Back to layer");
    assert_eq!(app.state.session.selected_effect(), None);
    assert!(text(&settle(&mut app, &ctx), "Projection").is_some());
    click_text(&mut app, &ctx, "Levels (Base Color)");
    assert_eq!(app.state.session.selected_effect(), Some(levels));
    // A Paint effect takes the brush, even on a fill layer.
    click_text(&mut app, &ctx, &format!("{} Add", icons::PLUS));
    click_text(&mut app, &ctx, &format!("{}  Add paint", icons::PAINT_BRUSH));
    let paint = app.state.session.selected_layer().unwrap().content_effects[1].id;
    assert_eq!(app.state.session.brush.target, subcraft_paint::PaintTarget::ContentEffect(paint));
    assert!(active(&app, Tab::Brush));
    assert_eq!(app.state.session.history().entries().len(), history + 3);
}

/// A frame whose events first go through the app's raw-input hook (touch gestures, pen fixer),
/// as eframe runs it.
fn hooked_frame(app: &mut SubcraftApp, ctx: &egui::Context, events: Vec<Event>) {
    let mut raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1600.0, 1300.0))), events, ..Default::default() };
    eframe::App::raw_input_hook(app, ctx, &mut raw);
    let mut out = ctx.run_ui(raw, |ui| app.workspace(ui));
    out.textures_delta.clear();
}

/// What egui-winit sends for a finger: the touch, then mouse events for the first finger only.
fn finger(id: u64, phase: egui::TouchPhase, pos: Pos2, mouse: bool) -> Vec<Event> {
    let mut ev = vec![Event::Touch { device_id: egui::TouchDeviceId(3), id: egui::TouchId(id), phase, pos, force: None }];
    if mouse {
        let press = |pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        match phase {
            egui::TouchPhase::Start => ev.extend([Event::PointerMoved(pos), press(true)]),
            egui::TouchPhase::Move => ev.push(Event::PointerMoved(pos)),
            _ => ev.extend([press(false), Event::PointerGone]),
        }
    }
    ev
}

/// Issue #805: in the real 3D view a finger turns the camera and never paints, two fingers
/// pinch to zoom; with Touch input on "Like a mouse" the same finger paints instead.
#[test]
fn fingers_on_the_3d_view_move_the_camera_and_only_like_a_mouse_paints() {
    use egui::TouchPhase::{End, Move, Start};
    let (mut app, ctx, _) = setup();
    app.dock = DockState::new(vec![Tab::Viewport]);
    app.state.tool = crate::state::Tool::Brush;
    settle(&mut app, &ctx);
    let c = app.state.last_view_rect.center();
    assert!(app.state.last_view_rect.width() > 100.0);
    let pushes = app.state.session.history().pushes();
    let yaw = app.state.camera.yaw;
    hooked_frame(&mut app, &ctx, finger(1, Start, c, true));
    for step in 1..=4 {
        hooked_frame(&mut app, &ctx, finger(1, Move, c + egui::vec2(15.0 * step as f32, 0.0), true));
        assert!(!app.state.painting, "a finger never starts a stroke");
    }
    hooked_frame(&mut app, &ctx, finger(1, End, c + egui::vec2(60.0, 0.0), true));
    settle(&mut app, &ctx);
    assert!((app.state.camera.yaw - yaw).abs() > 0.1, "one finger orbits: {} -> {}", yaw, app.state.camera.yaw);
    assert_eq!(app.state.session.history().pushes(), pushes, "nothing was painted");

    // Two fingers spreading apart zoom in.
    let distance = app.state.camera.distance;
    let (a, b) = (c - egui::vec2(40.0, 0.0), c + egui::vec2(40.0, 0.0));
    hooked_frame(&mut app, &ctx, [finger(1, Start, a, true), finger(2, Start, b, false)].concat());
    hooked_frame(&mut app, &ctx, [finger(1, Move, a - egui::vec2(40.0, 0.0), true), finger(2, Move, b + egui::vec2(40.0, 0.0), false)].concat());
    hooked_frame(&mut app, &ctx, [finger(2, End, b + egui::vec2(40.0, 0.0), false), finger(1, End, a - egui::vec2(40.0, 0.0), true)].concat());
    settle(&mut app, &ctx);
    assert!(app.state.camera.distance < distance * 0.75, "pinching out zooms in: {distance} -> {}", app.state.camera.distance);
    assert_eq!(app.state.session.history().pushes(), pushes);

    // Like a mouse: the finger paints and the camera stays.
    app.state.recovery.prefs.touch_mode = crate::touch::TouchMode::Mouse;
    let yaw = app.state.camera.yaw;
    hooked_frame(&mut app, &ctx, finger(1, Start, c, true));
    for step in 1..=4 {
        hooked_frame(&mut app, &ctx, finger(1, Move, c + egui::vec2(15.0 * step as f32, 0.0), true));
    }
    hooked_frame(&mut app, &ctx, finger(1, End, c + egui::vec2(60.0, 0.0), true));
    settle(&mut app, &ctx);
    assert_eq!(app.state.camera.yaw, yaw, "the camera stays");
    assert!(app.state.session.history().pushes() > pushes, "the finger painted a stroke");
}
