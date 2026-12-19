//! Edit in PhotoCraft in the Layers panel: banner while running, Stop ends the exchange.
use subcraft_app::Session;
use subcraft_app::photocraft::Exchange;
use subcraft_ui::{panels::layers, state::UiState};

fn frame(state: &mut UiState, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
    let mut output = ctx.run_ui(egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(360.0, 500.0))), ..Default::default() }, |ui| layers::show(state, ui));
    output.textures_delta.clear();
    output
}

fn find(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
    output.shapes.iter().find_map(|s| match &s.shape {
        egui::epaint::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
        _ => None,
    })
}

#[test]
fn banner_shows_while_editing_and_stop_ends_the_exchange() {
    let mut state = UiState::new(Session::new(subcraft_mesh::primitives::cube(2.0), 64), None);
    let ctx = egui::Context::default();
    subcraft_ui::theme::apply(&ctx);
    for _ in 0..2 { frame(&mut state, &ctx, vec![]); }
    assert!(find(&frame(&mut state, &ctx, vec![]), "Editing in PhotoCraft").is_none());

    let dir = std::env::temp_dir().join(format!("subcraft-photocraft-ui-{}", std::process::id()));
    state.photocraft = Some(Exchange::start(&state.session, &dir, |_| Ok(())).unwrap());
    for _ in 0..2 { frame(&mut state, &ctx, vec![]); }
    let output = frame(&mut state, &ctx, vec![]);
    assert!(find(&output, "Editing in PhotoCraft").is_some());
    let stop = find(&output, "Stop").expect("Stop button");
    frame(&mut state, &ctx, vec![egui::Event::PointerMoved(stop), egui::Event::PointerButton { pos: stop, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() }]);
    frame(&mut state, &ctx, vec![egui::Event::PointerButton { pos: stop, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() }]);
    assert!(state.photocraft.is_none());
    assert!(find(&frame(&mut state, &ctx, vec![]), "Editing in PhotoCraft").is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

/// "Send to PhotoCraft says it is not installed, but it is": when PhotoCraft is found nowhere,
/// SubCraft asks where it is once, keeps the answer, and starts it from there.
#[cfg(unix)]
#[test]
fn photocraft_not_found_asks_where_it_is_and_remembers() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os(subcraft_app::photocraft::EXECUTABLE_ENV).is_some()
        || subcraft_app::photocraft::find_executable(None).is_some() {
        return; // a real PhotoCraft is installed here: nothing to ask
    }
    let mut state = UiState::new(Session::new(subcraft_mesh::primitives::cube(2.0), 64), None);
    let dir = std::env::temp_dir().join(format!("subcraft-photocraft-locate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // Cancelled: nothing starts, the status says how to fix it.
    state.start_photocraft_with(0.0, || None);
    assert!(state.photocraft.is_none());
    assert!(state.status.as_ref().unwrap().0.contains("not found"), "{:?}", state.status);

    // Another program: refused, not remembered.
    let other = dir.join("notepad");
    std::fs::write(&other, b"").unwrap();
    state.start_photocraft_with(0.0, || Some(other.clone()));
    assert!(state.photocraft.is_none());
    assert!(state.recovery.prefs.photocraft_path.is_empty());

    // PhotoCraft picked: it starts and the path is kept for next time.
    let fake = dir.join("photocraft");
    std::fs::write(&fake, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    state.start_photocraft_with(0.0, || Some(fake.clone()));
    assert!(state.photocraft.is_some(), "{:?}", state.status);
    assert_eq!(state.recovery.prefs.photocraft_path, fake.display().to_string());

    // Next time it is not asked again.
    state.photocraft = None;
    state.start_photocraft_with(0.0, || panic!("asked again"));
    assert!(state.photocraft.is_some(), "{:?}", state.status);
    state.photocraft = None;
    let _ = std::fs::remove_dir_all(&dir);
}
