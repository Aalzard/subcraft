//! Assets panel navigation: several types, folders, saved searches, sub-library tabs and the
//! thumbnail sizes, through the real panel.
use super::*;
use crate::panels::shelf_filter::{STARTER, YOURS, folder_path};
use egui::{Pos2, Rect};

fn state() -> UiState {
    UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::cube(1.0), 64), None)
}

fn frame(ctx: &egui::Context, s: &mut UiState, draw: fn(&mut UiState, &mut Ui)) -> egui::FullOutput {
    let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(420.0, 2400.0))), ..Default::default() }, |ui| draw(s, ui));
    out.textures_delta.clear();
    out
}

/// Texts drawn by the panel, with their positions.
fn texts(out: &egui::FullOutput) -> Vec<(String, Pos2)> {
    out.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos)),
        _ => None,
    }).collect()
}

fn drawn(s: &mut UiState, draw: fn(&mut UiState, &mut Ui)) -> Vec<(String, Pos2)> {
    let ctx = egui::Context::default();
    theme::apply(&ctx);
    let mut out = frame(&ctx, s, draw);
    for _ in 0..2 {
        out = frame(&ctx, s, draw);
    }
    texts(&out)
}

fn has(texts: &[(String, Pos2)], name: &str) -> bool {
    texts.iter().any(|(t, _)| t == name)
}

#[test]
fn ctrl_click_adds_and_removes_types_and_one_always_stays() {
    let mut nav = ShelfNav::new(ShelfTab::Materials);
    nav.click_type(ShelfTab::Environments, true);
    nav.click_type(ShelfTab::Alphas, true);
    assert_eq!(nav.tabs(), [ShelfTab::Materials, ShelfTab::Alphas, ShelfTab::Environments], "Painter's icon order");
    nav.click_type(ShelfTab::Alphas, true);
    assert_eq!(nav.tabs(), [ShelfTab::Materials, ShelfTab::Environments]);
    nav.click_type(ShelfTab::Materials, true);
    assert_eq!(nav.tabs(), [ShelfTab::Environments]);
    nav.click_type(ShelfTab::Environments, true);
    assert_eq!(nav.tabs(), [ShelfTab::Environments], "the last type cannot be deselected");
    nav.click_type(ShelfTab::Brushes, true);
    nav.click_type(ShelfTab::Filters, false);
    assert_eq!(nav.tabs(), [ShelfTab::Filters], "a plain click shows one type");
}

#[test]
fn the_search_is_one_query_that_round_trips() {
    let mut nav = ShelfNav::new(ShelfTab::Materials);
    nav.click_type(ShelfTab::SmartMaterials, true);
    nav.click_path(folder_path(STARTER, Some("Metal")), false);
    nav.filter.query = "rust n:-old".into();
    let query = nav.query();
    assert_eq!(query, "u:basematerial=,smartmaterial= p:/starter_assets/metal/^ rust n:-old");
    let mut back = ShelfNav::new(ShelfTab::Filters);
    back.apply_query(&query);
    assert_eq!(back.tabs(), nav.tabs());
    assert_eq!(back.paths, nav.paths);
    assert_eq!(back.filter.query, "rust n:-old");
    assert!(same_search(&query, &back.query()));
    back.filter.query.push('x');
    assert!(!same_search(&query, &back.query()), "typing more leaves the saved search");
    // A saved query without types keeps the types shown.
    assert!(same_search("rust", "u:basematerial= rust"));
    assert!(!same_search("u:alpha= rust", "u:basematerial= rust"));
}

#[test]
fn assets_are_placed_in_libraries_and_folders() {
    let s = state();
    let materials = items(&s, ShelfTab::Materials);
    assert_eq!(materials.len(), s.library.materials.len());
    assert!(materials.iter().all(|m| m.library == STARTER && m.folder.is_some()), "built-in materials sit in their category folder");
    let alphas = items(&s, ShelfTab::Alphas);
    assert!(alphas.iter().any(|a| a.starter && a.folder.as_deref() == Some("Starter pack")));
    assert!(alphas.iter().all(|a| !a.name.starts_with("Starter: ")), "starter tips are listed once, from the starter pack");
    assert!(items(&s, ShelfTab::Brushes).iter().all(|b| b.folder.as_deref().is_some_and(|f| f.ends_with("presets"))));
    assert!(!items(&s, ShelfTab::Brushes).is_empty() && !alphas.is_empty());
    assert!(CATEGORIES.iter().all(|c| items(&s, c.0).iter().all(|i| i.library == STARTER || i.library == YOURS)));
}

#[test]
fn locations_grey_out_folders_without_assets_of_the_selected_types() {
    let mut s = state();
    s.shelf.open(ShelfTab::Materials, "");
    let metal = s.library.materials[0].category;
    let at = |s: &UiState| locations(s, &Search::of(s)).into_iter().find(|l| l.library == STARTER && l.folder.as_deref() == Some(metal)).unwrap();
    let place = at(&s);
    assert!(place.applicable > 0 && place.assets >= place.applicable);
    s.shelf.open(ShelfTab::Environments, "");
    let place = at(&s);
    assert_eq!(place.applicable, 0, "no environment in a material category");
    assert!(place.assets > 0, "the folder still exists (greyed, not hidden)");
    // The search counts too.
    s.shelf.open(ShelfTab::Materials, "zzzz-no-such-asset!");
    assert_eq!(at(&s).applicable, 0);
}

#[test]
fn ctrl_selected_types_are_drawn_together_under_headings() {
    let mut s = state();
    s.shelf.open(ShelfTab::Materials, "");
    s.shelf.extra_tabs.push(ShelfTab::Environments);
    let t = drawn(&mut s, show);
    assert!(has(&t, &s.library.materials[0].name), "materials are shown");
    assert!(has(&t, &s.library.environments[0].name), "environments are shown with them");
    assert!(has(&t, "Materials") && has(&t, "Environments"), "each type has a heading");
}

#[test]
fn a_selected_folder_limits_the_assets_shown() {
    let mut s = state();
    s.shelf.open(ShelfTab::Materials, "");
    let category = s.library.materials[0].category;
    let other = s.library.materials.iter().find(|m| m.category != category).expect("two categories").name.clone();
    s.shelf.paths = vec![folder_path(STARTER, Some(category)).to_lowercase()];
    let t = drawn(&mut s, show);
    assert!(has(&t, &s.library.materials[0].name));
    assert!(!has(&t, &other), "{other} is in another folder");
    assert!(has(&t, category), "the breadcrumbs name the folder");
    // A library alone: every built-in material.
    s.shelf.paths = vec![folder_path(STARTER, None)];
    assert!(has(&drawn(&mut s, show), &other));
    s.shelf.paths = vec![folder_path(YOURS, None)];
    assert!(!has(&drawn(&mut s, show), &other), "nothing of the user's library on a fresh install");
}

#[test]
fn list_view_draws_one_row_per_asset() {
    let mut s = state();
    s.shelf.open(ShelfTab::Environments, "");
    set_preview_size(&mut s.recovery.prefs, "List");
    assert_eq!(preview_size_name(&s.recovery.prefs), "List");
    let t = drawn(&mut s, show);
    let rows: Vec<Pos2> = s.library.environments.iter().take(4).map(|e| t.iter().find(|(n, _)| *n == e.name).expect("drawn").1).collect();
    assert!(rows.windows(2).all(|w| (w[0].x - w[1].x).abs() < 0.5 && w[1].y >= w[0].y + LIST_ROW - 0.5), "names line up in rows: {rows:?}");
    set_preview_size(&mut s.recovery.prefs, "Large");
    assert_eq!((s.recovery.prefs.shelf_preview_size, s.recovery.prefs.shelf_list_view), (144, false));
    s.recovery.prefs.shelf_preview_size = 100;
    assert_eq!(preview_size_name(&s.recovery.prefs), "Medium", "an older free size reads as the nearest preset");
}

#[test]
fn saved_searches_keep_distinct_names() {
    let mut saved = Vec::new();
    assert_eq!(save_search(&mut saved, "Grunge", "u:texture= grunge".into()), "Grunge");
    assert_eq!(save_search(&mut saved, "grunge", "u:alpha=".into()), "grunge 2");
    assert_eq!(rename_search(&mut saved, 1, "Grunge"), Some(("grunge 2".into(), "Grunge 2".into())));
    assert_eq!(rename_search(&mut saved, 0, "Grunge"), Some(("Grunge".into(), "Grunge".into())), "keeping its own name is fine");
    assert_eq!(rename_search(&mut saved, 5, "x"), None);
}

#[test]
fn saved_searches_survive_in_the_preferences() {
    let mut prefs = crate::recovery::Preferences::default();
    save_search(&mut prefs.shelf_saved_searches, "Envs", "u:environment=".into());
    prefs.shelf_list_view = true;
    let back = crate::recovery::Preferences::from_json_lenient(&serde_json::to_string(&prefs).unwrap());
    assert_eq!(back.shelf_saved_searches, prefs.shelf_saved_searches);
    assert!(back.shelf_list_view);
    let old = crate::recovery::Preferences::from_json_lenient("{\"ui_size_percent\":100}");
    assert!(old.shelf_saved_searches.is_empty() && !old.shelf_list_view, "older settings files load");
}

#[test]
fn a_sub_library_tab_keeps_its_own_search_and_resets_to_it() {
    let mut s = state();
    s.shelf.open(ShelfTab::Materials, "");
    let id = s.shelf.add_sub_library("Envs".into(), "u:environment=".into());
    assert_eq!(s.shelf.open_sub_library, Some(id));
    let mut dock = crate::app::default_layout();
    crate::app::sync_sub_libraries(&mut dock, &mut s.shelf);
    let tab = crate::app::Tab::SubLibrary(id);
    let (at, shelf) = (dock.find_tab(&tab).expect("docked"), dock.find_tab(&crate::app::Tab::Shelf).unwrap());
    assert_eq!((at.surface, at.node), (shelf.surface, shelf.node), "docked beside the Assets panel");
    let t = drawn(&mut s, |s, ui| show_sub_library(s, ui, 1));
    assert!(has(&t, &s.library.environments[0].name), "the tab shows its search");
    assert!(!has(&t, &s.library.materials[0].name));
    assert_eq!(s.shelf.tabs(), [ShelfTab::Materials], "the main panel keeps its own search");
    // Searching inside the tab changes the tab only; Reset brings its query back.
    s.shelf.sub_libraries[0].nav.filter.query = "zzzz".into();
    assert!(!has(&drawn(&mut s, |s, ui| show_sub_library(s, ui, 1)), &s.library.environments[0].name));
    let mut nav = s.shelf.sub_libraries[0].nav.clone();
    nav.apply_query(&s.shelf.sub_libraries[0].query.clone());
    assert!(nav.filter.query.is_empty() && nav.tabs() == [ShelfTab::Environments]);
    // Closing it removes the tab; it has to be made again.
    s.shelf.close_sub_library(id);
    crate::app::sync_sub_libraries(&mut dock, &mut s.shelf);
    assert!(dock.find_tab(&tab).is_none());
    assert!(has(&drawn(&mut s, |s, ui| show_sub_library(s, ui, 1)), "This sub-library was closed. Make a new one from the Assets panel."));
}

#[test]
fn breadcrumbs_and_sections_are_drawn() {
    let mut s = state();
    s.shelf.open(ShelfTab::Materials, "");
    s.shelf.show_paths = true;
    s.shelf.show_saved = true;
    save_search(&mut s.recovery.prefs.shelf_saved_searches, "Metals", "u:basematerial= metal".into());
    let t = drawn(&mut s, show);
    assert!(has(&t, "All libraries"));
    assert!(has(&t, "Filter by path") && has(&t, "Hide non-applicable folders"));
    assert!(t.iter().any(|(n, _)| n.starts_with("Starter assets  (")), "libraries list with their counts");
    assert!(has(&t, "Saved searches") && has(&t, "Metals"));
    // Applying it shows its tag; the tag goes once the search changes.
    let saved = s.recovery.prefs.shelf_saved_searches[0].clone();
    let mut nav = s.shelf.nav();
    nav.apply_query(&saved.query);
    nav.saved = Some(saved.name.clone());
    s.shelf.set_nav(nav);
    let t = drawn(&mut s, show);
    assert!(t.iter().any(|(n, _)| n.starts_with("Metals  ")), "search tag");
    s.shelf.filter.query = "metal rust".into();
    drawn(&mut s, show);
    assert_eq!(s.shelf.saved, None);
}



/// QA 2026-11: a library named with non-ASCII letters showed "All libraries" in the breadcrumbs
/// while one of its folders was selected (paths are lowercased, the comparison was ASCII-only).
#[test]
fn breadcrumbs_find_libraries_and_folders_named_with_any_letters() {
    let place = |library: &str, folder: Option<&str>| Location { library: library.into(), folder: folder.map(Into::into), assets: 1, applicable: 1 };
    let places = [place("Été", None), place("Été", Some("Ömer Grunges"))];
    let path = places[1].path();
    assert_eq!(crumb_place(&path, &places), (Some("Été".to_string()), Some("Ömer Grunges".to_string())));
    assert_eq!(crumb_place(&places[0].path(), &places), (Some("Été".to_string()), None));
}

#[test]
fn the_built_in_grunge_is_a_texture_under_grunges_and_goes_into_masks() {
    use subcraft_assets::starter::{ENTRIES, GRUNGES, Kind};
    use subcraft_doc::MaskEffectKind;
    let mut s = state();
    let grunge = ENTRIES.iter().position(|e| e.kind == Kind::Texture).expect("a built-in grunge");
    let normal = ENTRIES.iter().position(|e| e.kind == Kind::Normal).unwrap();
    // Listed under Textures, in the Grunges folder (the chip filters on it); the normal maps keep theirs.
    let textures = items(&s, ShelfTab::Textures);
    let item = textures.iter().find(|i| i.starter && i.index == grunge).expect("listed under Textures");
    assert_eq!((item.name.as_str(), item.folder.as_deref()), ("Dirt Grunge", Some(GRUNGES)));
    assert!(items(&s, ShelfTab::NormalMaps).iter().filter(|i| i.starter).all(|i| i.folder.as_deref() == Some("Starter pack")));

    // It can go into a mask; a built-in normal map still cannot.
    assert!(is_starter_texture(ShelfDrag::Starter(grunge)) && !is_starter_texture(ShelfDrag::Starter(normal)));
    assert!(ghost_mask_accepts(ShelfDrag::Starter(grunge)) && !ghost_mask_accepts(ShelfDrag::Starter(normal)));
    assert_eq!(drop_label(ShelfDrag::Starter(grunge), false, Some("Rust"), true), "Use this image in the mask of \"Rust\"");
    assert_eq!(drop_label(ShelfDrag::Texture(0), false, Some("Rust"), true), "Use this image in the mask of \"Rust\"");

    s.run(vec![subcraft_app::Command::AddLayer(subcraft_app::NewLayer::Fill)], 0.0);
    let layer = s.session.selection().layer.unwrap();
    let images = |s: &UiState| s.session.selected_texture_set().find(layer).unwrap().mask.as_ref().map_or(0, |m| m.effects.iter().filter(|e| matches!(e.kind, MaskEffectKind::Image { .. })).count());
    apply_ghost_mask_drop(&mut s, layer, ShelfDrag::Starter(normal), 0.0);
    assert_eq!(images(&s), 0, "a normal map is refused");
    apply_ghost_mask_drop(&mut s, layer, ShelfDrag::Starter(grunge), 0.0);
    assert_eq!(images(&s), 1, "the grunge is an image effect of the new mask");
    // Dropped again (as on the mask's thumbnail): a second effect, and the same stored image.
    let resources = s.session.resources().iter().count();
    apply_ghost_mask_drop(&mut s, layer, ShelfDrag::Starter(grunge), 0.0);
    assert_eq!(images(&s), 2);
    assert_eq!(s.session.resources().iter().count(), resources, "the image is stored once");
}

/// Share of the preview's texels a generator reveals (its layer shows through the mask).
fn generator_coverage(scene: &PreviewScene, kind: subcraft_doc::GeneratorKind) -> f32 {
    let hidden = scene.composite(mask_preview_layer(scene.texture_set(), Vec::new()));
    let shown = scene.composite(generator_preview_layer(scene.texture_set(), kind));
    let (a, b) = (hidden.channel(ChannelKind::BaseColor).unwrap(), shown.channel(ChannelKind::BaseColor).unwrap());
    let n = a.width();
    let mut changed = 0u32;
    for y in 0..n {
        for x in 0..n {
            if a.get(x, y) != b.get(x, y) {
                changed += 1;
            }
        }
    }
    changed as f32 / (n * n) as f32
}

#[test]
fn every_shelf_generator_has_its_own_thumbnail_and_the_cube_gives_it_something_to_show() {
    let generators = crate::panels::layers::shelf_generators();
    let ids: std::collections::HashSet<AssetId> = generators.iter().map(|(name, _)| generator_thumb_id(name)).collect();
    assert_eq!(ids.len(), generators.len(), "one thumbnail id per generator");
    let scene = PreviewScene::generator_cube();
    let coverage: Vec<(String, f32)> = generators.into_iter().map(|(name, kind)| (name, generator_coverage(&scene, kind))).collect();
    let of = |name: &str| coverage.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("generator {name}")).1;
    // Edge wear follows the cube's edges, so it shows on part of the surface only.
    assert!((0.05..0.9).contains(&of("Edges")), "edges: {}", of("Edges"));
    assert!((0.05..0.95).contains(&of("Position Gradient")), "position gradient: {}", of("Position Gradient"));
    // The maps a generator reads from the mesh alone are baked for the preview.
    for map in ["Mesh Map: Ambient Occlusion", "Mesh Map: Curvature", "Mesh Map: World Space Normal", "Mesh Map: Position", "Mesh Map: Thickness"] {
        assert!(of(map) > 0.5, "{map}: {}", of(map));
    }
    // A few have nothing to show without an input of their own (a picked point, a layer below,
    // an ID map); every other tile is a real preview.
    let blank: Vec<&str> = coverage.iter().filter(|(_, c)| *c == 0.0).map(|(n, _)| n.as_str()).collect();
    assert_eq!(blank, ["3D Distance", "Grayscale Conversion", "Mesh Map: ID"], "{coverage:?}");
}

/// Every material filter has its own thumbnail id, and its preview layer changes the plain
/// steel cube it is shown on (so the tile is not a blank cube). PBR Validate recolours it.
#[test]
fn material_filter_thumbnails_show_the_filter_on_the_preview_cube() {
    use subcraft_core::ChannelKind;
    let filters = subcraft_doc::MaterialFilter::ALL;
    let ids: std::collections::HashSet<AssetId> = filters.iter().map(|f| material_filter_thumb_id(f.label())).collect();
    assert_eq!(ids.len(), filters.len());
    let scene = subcraft_app::thumbnails::PreviewScene::generator_cube();
    let ts = scene.texture_set();
    let texels = |c: &subcraft_compositor::Composite, k: ChannelKind| -> Vec<[f32; 4]> {
        let img = c.channel(k).unwrap();
        (0..img.width() * img.height()).map(|i| img.get(i % img.width(), i / img.width())).collect()
    };
    let mut plain_layer = material_filter_preview_layer(ts, filters[0]);
    plain_layer.content_effects.clear();
    let plain = scene.composite(plain_layer);
    for f in filters {
        let shown = scene.composite(material_filter_preview_layer(ts, f));
        let changed: usize = [ChannelKind::BaseColor, ChannelKind::Roughness, ChannelKind::Metallic]
            .into_iter()
            .map(|k| texels(&shown, k).iter().zip(texels(&plain, k)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| (x - y).abs() > 0.02)).count())
            .sum();
        assert!(changed > 200, "{} shows on its thumbnail: {changed} texels differ", f.label());
        assert!(texels(&shown, ChannelKind::BaseColor).iter().all(|p| p.iter().all(|v| v.is_finite())));
    }
}


/// Forum question 2026-12: a saved smart material only showed under Mine. Right-click >
/// Category files it under a category tab (Metal...) by moving its file into that library
/// sub-folder; a new category becomes a tab of its own.
#[test]
fn a_saved_smart_material_can_be_filed_under_a_category_tab() {
    use crate::panels::shelf_filter::Chip;
    use subcraft_app::assets::{UserAssetKind, UserLibrary};
    let root = std::env::temp_dir().join(format!("subcraft-shelf-category-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut s = state().with_user_library(Some(UserLibrary::new(&root)));
    s.session.execute(subcraft_app::Command::AddLayer(subcraft_app::NewLayer::Fill)).unwrap();
    let layer = s.session.selected_layer().unwrap().id;
    crate::panels::layers::save_to_library(&mut s, layer, false, 0.0);
    let i = s.library.smart_materials.iter().position(|m| m.user_file.is_some()).expect("saved");
    let name = s.library.smart_materials[i].name.clone();
    let shows_under = |s: &UiState, chip: Chip| {
        let mut s2_nav = s.shelf.nav();
        s2_nav.filter.chip = chip;
        let search = Search { nav: s2_nav, query: crate::panels::shelf_filter::Query::parse("") };
        items(s, ShelfTab::SmartMaterials).iter().any(|it| it.name == name && search.matches(it))
    };
    assert!(shows_under(&s, Chip::Mine) && !shows_under(&s, Chip::Category("Metal".into())), "only Mine at first");

    set_category(&mut s, ShelfTab::SmartMaterials, i, Some("Metal".into()), 0.0);
    let file = s.library.smart_materials[i].user_file.clone().unwrap();
    assert!(file.exists() && file.parent().unwrap().ends_with("Metal"), "{}", file.display());
    assert!(shows_under(&s, Chip::Category("Metal".into())) && shows_under(&s, Chip::Mine), "Metal tab, and still Mine");
    assert!(!shows_under(&s, Chip::Category("Plastic".into())));
    // It survives a restart: the library lists it from the Metal folder.
    assert!(UserLibrary::new(&root).list(UserAssetKind::SmartMaterial).contains(&file));

    // A category of the user's own becomes a tab (once).
    set_category(&mut s, ShelfTab::SmartMaterials, i, Some("Trim Sheets".into()), 0.0);
    let choices = category_choices(&s, ShelfTab::SmartMaterials);
    assert_eq!(choices.iter().filter(|c| *c == "Trim Sheets").count(), 1, "{choices:?}");
    assert!(choices.iter().any(|c| c == "Metal"), "the built-in tabs stay");
    s.shelf.open(ShelfTab::SmartMaterials, "");
    assert!(has(&drawn(&mut s, show), "Trim Sheets"), "drawn as a chip");
    assert!(shows_under(&s, Chip::Category("Trim Sheets".into())) && !shows_under(&s, Chip::Category("Metal".into())));

    // No category: back to Mine only, and the emptied folder is gone.
    set_category(&mut s, ShelfTab::SmartMaterials, i, None, 0.0);
    assert!(!root.join("smart-materials").join("Trim Sheets").exists());
    assert!(shows_under(&s, Chip::Mine) && !shows_under(&s, Chip::Category("Trim Sheets".into())));
    assert!(!category_choices(&s, ShelfTab::SmartMaterials).iter().any(|c| c == "Trim Sheets"));
    let _ = std::fs::remove_dir_all(&root);
}
