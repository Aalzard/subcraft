//! "BRUSH" header at the top of the brush settings: the active brush's name and a preview of its
//! tip (one stamp and an example stroke), like Substance Painter's brush properties showing the
//! selected alpha. Stamp brushes (normal / height) have their own block in `stamp_brush`.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use egui::{RichText, Ui};

use crate::state::UiState;
use crate::theme;
use crate::widgets::hint;

/// Preview size in points (same as the stamp brush preview).
pub const PREVIEW: [u32; 2] = [264, 88];

/// The rendered tip preview and the brush state it shows.
#[derive(Default)]
pub struct PreviewCache {
    key: u64,
    texture: Option<egui::TextureHandle>,
    /// The material sphere and the material values it shows.
    material_key: u64,
    material: Option<egui::TextureHandle>,
    /// Turn of the preview's light around the sphere (radians), set by dragging it.
    pub light_yaw: f32,
    /// Painter's custom test stroke: the path dragged over the tip preview (preview pixels);
    /// empty for the default example.
    pub test_stroke: Vec<glam::Vec2>,
}

/// Side of the material preview sphere in texels (and points).
pub const SPHERE: usize = 64;

/// The values the material sphere shows: enabled channels' values, neutral otherwise.
fn sphere_texel(m: &subcraft_paint::BrushMaterial) -> subcraft_materials::uv_material::UvTexel {
    use subcraft_core::ChannelKind as K;
    let d = subcraft_materials::uv_material::UvTexel::default();
    let value = |k: K| m.channels.get(&k).filter(|c| c.enabled).map(|c| c.value.0);
    subcraft_materials::uv_material::UvTexel {
        base: value(K::BaseColor).unwrap_or(d.base),
        roughness: value(K::Roughness).map_or(d.roughness, |v| v[0]),
        metallic: value(K::Metallic).map_or(d.metallic, |v| v[0]),
        ..d
    }
}

/// Painter's Material Preview: a sphere lit by the studio light of the 2D view's Material
/// display ([`subcraft_materials::uv_material::shade`]) with the brush material's base colour,
/// roughness and metallic (images in slots are not shown). Antialiased edge, sRGB.
pub fn sphere_image(m: &subcraft_paint::BrushMaterial, light_yaw: f32) -> egui::ColorImage {
    let t = sphere_texel(m);
    let light = subcraft_materials::uv_material::light_turned(light_yaw);
    let mut rgba = Vec::with_capacity(SPHERE * SPHERE * 4);
    for py in 0..SPHERE {
        for px in 0..SPHERE {
            let x = (px as f32 + 0.5) / SPHERE as f32 * 2.0 - 1.0;
            let y = (py as f32 + 0.5) / SPHERE as f32 * 2.0 - 1.0;
            let r2 = x * x + y * y;
            let coverage = ((1.0 - r2.sqrt()) * SPHERE as f32 * 0.5 + 0.5).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            // The sphere's normal facing the viewer (screen y down, normal y up).
            let z = (1.0 - r2.min(1.0)).sqrt();
            let normal = [x * 0.5 + 0.5, -y * 0.5 + 0.5, z * 0.5 + 0.5];
            let c = subcraft_materials::uv_material::shade_lit(subcraft_materials::uv_material::UvTexel { normal, ..t }, light);
            let srgb = subcraft_core::color::linear3_to_srgb(c.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }));
            rgba.extend(srgb.map(|v| (v * 255.0).round() as u8));
            rgba.push((coverage * 255.0).round() as u8);
        }
    }
    egui::ColorImage::from_rgba_unmultiplied([SPHERE, SPHERE], &rgba)
}

fn material_key(m: &subcraft_paint::BrushMaterial, light_yaw: f32) -> u64 {
    let t = sphere_texel(m);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for v in t.base.into_iter().chain([t.roughness, t.metallic, light_yaw]) {
        v.to_bits().hash(&mut h);
    }
    h.finish()
}

/// Re-render the material sphere when the brush material's values changed.
pub fn refresh_material(state: &mut UiState, ctx: &egui::Context) -> egui::TextureId {
    let yaw = state.tip_preview.light_yaw;
    let key = material_key(&state.session.brush.material, yaw);
    if state.tip_preview.material_key != key || state.tip_preview.material.is_none() {
        let image = sphere_image(&state.session.brush.material, yaw);
        state.tip_preview.material = Some(ctx.load_texture("brush-material-preview", image, egui::TextureOptions::LINEAR));
        state.tip_preview.material_key = key;
    }
    state.tip_preview.material.as_ref().expect("rendered above").id()
}

fn preview_key(state: &UiState) -> u64 {
    let b = &state.session.brush;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.alpha.as_ref().map(|a| Arc::as_ptr(a) as usize).hash(&mut h);
    for v in [b.settings.hardness, b.settings.spacing, b.settings.angle_deg, b.settings.roundness, b.settings.flow] {
        v.to_bits().hash(&mut h);
    }
    for p in &state.tip_preview.test_stroke {
        (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
    }
    h.finish()
}

/// Re-render the preview when the tip or its shape settings changed. Returns the texture.
pub fn refresh(state: &mut UiState, ctx: &egui::Context) -> egui::TextureId {
    let key = preview_key(state);
    if state.tip_preview.key != key || state.tip_preview.texture.is_none() {
        let b = &state.session.brush;
        let path = &state.tip_preview.test_stroke;
        let rgba = if path.is_empty() {
            subcraft_paint::tip_preview::render_tip_preview(b.alpha.as_deref(), &b.settings, PREVIEW[0], PREVIEW[1])
        } else {
            subcraft_paint::tip_preview::render_tip_stroke(b.alpha.as_deref(), &b.settings, PREVIEW[0], PREVIEW[1], path)
        };
        let image = egui::ColorImage::from_rgba_unmultiplied([PREVIEW[0] as usize, PREVIEW[1] as usize], &rgba);
        state.tip_preview.texture = Some(ctx.load_texture("brush-tip-preview", image, egui::TextureOptions::LINEAR));
        state.tip_preview.key = key;
    }
    state.tip_preview.texture.as_ref().expect("rendered above").id()
}

/// Title of the header: the Shelf preset that set the brush, else the tip's name.
pub fn title(state: &UiState) -> String {
    let tip = &state.session.brush.alpha_name;
    match &state.selected_brush {
        Some((name, t)) if t == tip => name.clone(),
        _ => tip.strip_prefix("Starter: ").unwrap_or(tip).to_string(),
    }
}

/// Draws the header; nothing while a stamp brush is active (its own block shows it).
pub fn show(state: &mut UiState, ui: &mut Ui) {
    if state.session.brush.material.stamp.is_some() {
        return;
    }
    let texture = refresh(state, ui.ctx());
    let sphere = refresh_material(state, ui.ctx());
    let title = title(state);
    let tip = state.session.brush.alpha_name.clone();
    let pending = state.asset_preview.pending_brush().map(|(n, p)| (n == tip, p)).filter(|(same, _)| *same).map(|(_, p)| p);
    egui::Frame::new()
        .fill(theme::BG_2())
        .stroke(egui::Stroke::new(1.0, theme::ACCENT()))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.label(RichText::new("BRUSH").strong().small().color(theme::ACCENT()));
            ui.label(RichText::new(&title).color(theme::TEXT()));
            let tip_name = tip.strip_prefix("Starter: ").unwrap_or(&tip);
            if tip_name != title {
                ui.label(RichText::new(format!("Tip: {tip_name}")).small().color(theme::TEXT_DIM()));
            }
            ui.add_space(4.0);
            // Shrinks with a narrow panel (never widens the card past it).
            let w = ui.available_width().min(PREVIEW[0] as f32).max(1.0);
            let preview = ui.add(egui::Image::new((texture, egui::vec2(w, w * PREVIEW[1] as f32 / PREVIEW[0] as f32))).corner_radius(3.0).sense(egui::Sense::click_and_drag()))
                .on_hover_text("Drag here to try the brush along your own stroke · double-click: back to the example");
            // Painter: click-drag in the Brush Preview draws a custom test stroke.
            if preview.double_clicked() {
                state.tip_preview.test_stroke.clear();
            } else if let Some(pos) = preview.interact_pointer_pos().filter(|_| preview.dragged() || preview.drag_started()) {
                if preview.drag_started() {
                    state.tip_preview.test_stroke.clear();
                }
                let rect = preview.rect;
                let p = glam::Vec2::new((pos.x - rect.min.x) / rect.width() * PREVIEW[0] as f32, (pos.y - rect.min.y) / rect.height() * PREVIEW[1] as f32);
                if state.tip_preview.test_stroke.last().is_none_or(|q| q.distance(p) >= 2.0) {
                    state.tip_preview.test_stroke.push(p);
                }
            }
            // Painter's Material Preview: the paint material on a lit sphere.
            ui.horizontal(|ui| {
                let r = ui.add(egui::Image::new((sphere, egui::vec2(SPHERE as f32, SPHERE as f32))).sense(egui::Sense::drag()))
                    .on_hover_text("The brush material (base colour, roughness, metallic) on a lit sphere · drag to turn the light");
                if r.dragged() {
                    state.tip_preview.light_yaw = (state.tip_preview.light_yaw + r.drag_delta().x * 0.03).rem_euclid(std::f32::consts::TAU);
                }
                ui.label(RichText::new("Material").small().color(theme::TEXT_DIM()));
            });
            preset_changed_row(state, ui);
            if let Some(p) = pending {
                loading_row(ui, p);
            } else {
                hint(ui, "Tip preview: one stamp and an example stroke. Change the brush in Shelf › Brushes");
            }
        });
    ui.add_space(6.0);
}

#[cfg(test)]
mod material_preview_tests {
    use super::*;
    use subcraft_core::{ChannelKind, ChannelValue};

    #[test]
    fn the_sphere_shows_the_material_lit() {
        let red = subcraft_paint::BrushMaterial::with(&[(ChannelKind::BaseColor, ChannelValue::rgb(0.8, 0.05, 0.05)), (ChannelKind::Roughness, ChannelValue::scalar(0.6))]);
        let img = sphere_image(&red, 0.0);
        assert_eq!(img.size, [SPHERE, SPHERE]);
        let at = |x: usize, y: usize| img.pixels[y * SPHERE + x];
        assert_eq!(at(0, 0).a(), 0, "outside the sphere is transparent");
        let centre = at(SPHERE / 2, SPHERE / 2);
        assert!(centre.a() == 255 && centre.r() > 2 * centre.g(), "red in the middle: {centre:?}");
        // Lit from the upper left: the upper-left side is brighter than the lower right.
        let (ul, lr) = (at(SPHERE / 4, SPHERE / 4), at(3 * SPHERE / 4, 3 * SPHERE / 4));
        assert!(ul.r() > lr.r(), "{ul:?} vs {lr:?}");
        // A disabled channel shows the neutral value; the key follows the values.
        let mut off = red.clone();
        off.disable(ChannelKind::BaseColor);
        assert_eq!(sphere_texel(&off).base, subcraft_materials::uv_material::UvTexel::default().base);
        assert_ne!(material_key(&red, 0.0), material_key(&off, 0.0));
        // Turning the light a quarter: the key changes and the bright side moves to the right.
        assert_ne!(material_key(&red, 0.0), material_key(&red, 1.0));
        let turned = sphere_image(&red, std::f32::consts::FRAC_PI_2);
        let at2 = |x: usize, y: usize| turned.pixels[y * SPHERE + x];
        assert!(at2(3 * SPHERE / 4, SPHERE / 2).r() > at2(SPHERE / 4, SPHERE / 2).r());
    }
}

/// "Loading full resolution…" with a spinner, while a thumbnail stands in for the image.
/// The preset the brush was loaded from, when the brush has changed since: a library preset
/// offers Save to preset ("Update from current tool"), a built-in one says how to keep the
/// change. Issue #815: a duplicated preset given a new alpha, size or flow lost it all on
/// restart, as nothing said the preset file had not changed.
pub fn changed_preset(state: &UiState) -> Option<(usize, bool)> {
    let name = state.active_preset.as_deref()?;
    let index = state.brush_presets.iter().position(|p| p.name == name && p.user_file == state.active_preset_file)?;
    let preset = &state.brush_presets[index];
    state.session.differs_from_preset(preset).then_some((index, preset.user_file.is_some()))
}

fn preset_changed_row(state: &mut UiState, ui: &mut Ui) {
    let Some((index, user)) = changed_preset(state) else { return };
    let name = state.brush_presets[index].name.clone();
    ui.add_space(2.0);
    if !user {
        hint(ui, &format!("Changed from the built-in preset \"{name}\": right-click in this panel › Create preset to keep it"));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Changed from \"{name}\"")).small().color(theme::TEXT_DIM()));
        if ui.small_button(format!("{}  Save to preset", crate::icons::SAVE))
            .on_hover_text("Write the current tip, settings and material into this preset's file (same as right-click it in the Shelf › Update from current tool)")
            .clicked()
        {
            let now = ui.input(|i| i.time);
            crate::panels::shelf::apply_preset_action(state, index, crate::panels::shelf::PresetAction::Update, now);
        }
    });
}

pub fn loading_row(ui: &mut Ui, progress: f32) {
    ui.horizontal_wrapped(|ui| {
        ui.add(egui::Spinner::new().size(12.0));
        let pct = if progress > 0.0 { format!(" {:.0}%", progress * 100.0) } else { String::new() };
        ui.label(RichText::new(format!("Loading full resolution…{pct} (painting uses the preview meanwhile)")).small().color(theme::TEXT_DIM()));
    });
}

#[cfg(test)]
mod preset_save_tests {
    use super::*;
    use crate::panels::shelf::{PresetAction, apply_preset_action};

    /// Issue #815: duplicate a preset, give it another alpha and size, and the brush header offers
    /// to save that into the copy; saved, the file holds it and nothing is pending.
    #[test]
    fn a_changed_duplicate_offers_save_to_preset_and_saves_into_its_file() {
        let dir = std::env::temp_dir().join(format!("subcraft-815-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lib = subcraft_app::assets::UserLibrary::new(dir.clone());
        let mut s = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::cube(1.0), 64), None).with_user_library(Some(lib));
        if !s.brush_presets.iter().any(|p| p.name == "Dirt Grunge") {
            s.brush_presets = subcraft_app::brush_preset::builtin();
        }
        let i = s.brush_presets.iter().position(|p| p.name == "Dirt Grunge").unwrap();
        let grunge = s.brush_presets[i].clone();
        s.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&grunge), 0.0);
        assert_eq!(changed_preset(&s), None, "just loaded");

        // Changed first, duplicated after: the copy is what the change can be saved to.
        s.session.brush.settings.size = 2.5;
        assert_eq!(changed_preset(&s), Some((i, false)), "a built-in preset only says how to keep it");
        apply_preset_action(&mut s, i, PresetAction::Duplicate, 0.0);
        let copy = i + 1;
        assert_eq!(s.brush_presets[copy].name, "Dirt Grunge copy");
        assert_eq!(s.active_preset.as_deref(), Some("Dirt Grunge copy"));
        assert_eq!(changed_preset(&s), Some((copy, true)));

        // A new alpha from the alpha slot.
        let splatter = s.library.alphas.iter().find(|a| a.name == "Splatter").cloned().unwrap();
        s.session.set_brush_alpha(&splatter);
        s.selected_brush = None;
        assert_eq!(changed_preset(&s), Some((copy, true)));

        apply_preset_action(&mut s, copy, PresetAction::Update, 0.0);
        assert_eq!(changed_preset(&s), None, "saved");
        assert_eq!(s.selected_brush.as_ref().map(|(n, _)| n.as_str()), Some("Dirt Grunge copy"), "the header names the preset again");
        let file = s.brush_presets[copy].user_file.clone().unwrap();
        let on_disk = subcraft_app::brush_preset::load_brush_preset(&file).unwrap();
        assert_eq!(on_disk.tip.as_deref(), Some("Splatter"));
        assert_eq!(on_disk.settings.size, 2.5);

        // Renaming keeps the link; deleting drops it.
        apply_preset_action(&mut s, copy, PresetAction::Rename("Wet Splatter".into()), 0.0);
        assert_eq!(s.active_preset.as_deref(), Some("Wet Splatter"));
        apply_preset_action(&mut s, copy, PresetAction::Delete, 0.0);
        assert_eq!(s.active_preset, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The hint on a changed built-in says "Create preset to keep it". The created preset takes
    /// the built-in's name; it used to leave the brush tied to the built-in, so the hint stayed
    /// and a later change never offered Save to preset.
    #[test]
    fn a_preset_created_from_a_changed_built_in_takes_over() {
        let dir = std::env::temp_dir().join(format!("subcraft-815-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lib = subcraft_app::assets::UserLibrary::new(dir.clone());
        let mut s = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::cube(1.0), 64), None).with_user_library(Some(lib));
        if !s.brush_presets.iter().any(|p| p.name == "Dirt Grunge") {
            s.brush_presets = subcraft_app::brush_preset::builtin();
        }
        let i = s.brush_presets.iter().position(|p| p.name == "Dirt Grunge").unwrap();
        let grunge = s.brush_presets[i].clone();
        s.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&grunge), 0.0);
        s.session.brush.settings.size = 2.5;
        assert_eq!(changed_preset(&s), Some((i, false)));

        crate::panels::brush::create_preset(&mut s, subcraft_app::brush_preset::PresetKind::Brush, 0.0);
        let mine = s.brush_presets.len() - 1;
        assert!(s.brush_presets[mine].user_file.is_some());
        assert_eq!(s.brush_presets[mine].name, "Dirt Grunge", "same name as the built-in");
        assert_eq!(changed_preset(&s), None, "the new preset is the brush in use, no hint left");

        s.session.brush.settings.size = 4.0;
        assert_eq!(changed_preset(&s), Some((mine, true)), "Save to preset targets the new file, not the built-in");

        // Loading the built-in again ties the brush back to the built-in, even with the same name.
        s.select_shelf_brush(subcraft_app::brush_preset::ShelfBrush::Preset(&grunge), 0.0);
        s.session.brush.settings.size = 3.0;
        assert_eq!(changed_preset(&s), Some((i, false)));
        std::fs::remove_dir_all(&dir).ok();
    }
}
