//! Brush image widgets dispatch tool commands; import and paint behavior live in app/paint.
use super::{
    properties::{image_row, projection_editor},
    shelf::ShelfDrag,
};
use crate::{
    files::{self, Purpose},
    state::UiState,
    theme,
    widgets::{self, channel_value, hint, quiet_button},
};
use egui::{RichText, Ui};
use subcraft_app::Command;
use subcraft_paint::{BrushChannel, NormalPaintBlend};

/// Blending modes a brush channel offers: the layer modes, without Passthrough / Disable (layer
/// ideas) and the normal-map modes outside the Normal channel.
pub fn blend_offered(mode: subcraft_doc::BlendMode, kind: subcraft_core::ChannelKind) -> bool {
    use subcraft_doc::BlendMode as B;
    match mode {
        B::Passthrough | B::Disable => false,
        B::NormalMapCombine | B::NormalMapDetail | B::NormalMapInverseDetail => kind == subcraft_core::ChannelKind::Normal,
        _ => true,
    }
}

/// A layer Normal blend that keeps the normals of the layers below visible under fully painted
/// texels (the normal-map modes); Normal / Replace and the others cover them.
pub fn layers_below_show_through(mode: subcraft_doc::BlendMode) -> bool {
    use subcraft_doc::BlendMode as B;
    matches!(mode, B::NormalMapCombine | B::NormalMapDetail | B::NormalMapInverseDetail)
}

pub fn show(state: &mut UiState, ui: &mut Ui) {
    let mask_target = state.session.brush.target.is_mask();
    let mut material = state.session.brush.material.clone();
    let original = material.clone();
    let mut cover_below = None;
    let mut dropped = None;
    let mut starter_dropped = None;
    // While a texture is being dragged, channels that are switched off still accept it (the app
    // switches the channel on when it receives the image).
    let dragging_texture = egui::DragAndDrop::payload::<ShelfDrag>(ui.ctx()).is_some_and(|d| matches!(*d, ShelfDrag::Texture(_) | ShelfDrag::Starter(_)));
    if quiet_button(ui, crate::icons::PAINT_BUCKET, "Paint whole material…")
        .on_hover_text("Choose named texture maps for the brush; only imported channels paint")
        .clicked()
    {
        files::pick(
            ui.ctx(),
            Purpose::BrushTextureSet,
            files::IMAGES,
            true,
            Some("Brush material maps"),
        );
    }
    hint(
        ui,
        "Choose images or drop Shelf › Textures onto a channel. Images replace flat values.",
    );
    ui.add_space(4.0);
    let states: Vec<_> = state.session.channels().into_iter().map(|k| (k, material.channels.get(&k).is_some_and(|c| c.enabled))).collect();
    if let Some((channel, solo)) = super::properties::channel_toggles(ui, &states) {
        let _ = state.session.execute(Command::ToggleBrushChannel { channel, solo });
        material = state.session.brush.material.clone();
    }
    for kind in state.session.channels() {
        ui.push_id(kind, |ui| {
            let entry = material.channels.entry(kind).or_insert(BrushChannel {
                enabled: false,
                value: kind.default_paint_value(),
            });
            let mut pick = false;
            let enabled = entry.enabled;
            if !enabled && !dragging_texture { return; }
            ui.add_space(theme::SP_XS);
            let has_image = material.textures.contains_key(&kind);
            let row = egui::Frame::new()
                .fill(theme::BG_2())
                .stroke(egui::Stroke::new(1.0, theme::BORDER_SOFT()))
                .inner_margin(egui::Margin::same(theme::SP_M as i8))
                .corner_radius(6)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(kind.display_name()).font(theme::font_strong(12.5)).color(theme::TEXT()));
                        // Painter's per-channel tool blending (greyed out when painting a mask).
                        if enabled && !mask_target {
                            // Field access: `entry` borrows the channel map meanwhile.
                            let current = material.channel_blend.get(&kind).copied().unwrap_or(subcraft_doc::BlendMode::Normal);
                            let modes = subcraft_doc::BlendMode::ALL.into_iter().filter(|m| blend_offered(*m, kind));
                            let picked = egui::ComboBox::from_id_salt(("brush_channel_blend", kind)).width(132.0).selected_text(format!("Blend: {}", current.label()))
                                .show_ui(ui, |ui| super::layers::blend_mode_list(ui, modes, current))
                                .inner
                                .flatten();
                            match picked {
                                Some(subcraft_doc::BlendMode::Normal) => { material.channel_blend.remove(&kind); }
                                Some(mode) => { material.channel_blend.insert(kind, mode); }
                                None => {}
                            }
                        }
                        if !enabled {
                            ui.weak("drop the image here to use it");
                        } else if !has_image {
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    pick = quiet_button(ui, crate::icons::IMAGE, "Image…")
                                        .on_hover_text(
                                            "Choose image… or drop a texture from the shelf",
                                        )
                                        .clicked();
                                },
                            );
                        }
                    });
                    if !enabled {
                    } else if let Some(&id) = material.textures.get(&kind) {
                        pick = image_row(ui, state, id);
                        if quiet_button(ui, crate::icons::X, "Clear image").clicked() {
                            material.textures.remove(&kind);
                        }
                    } else if entry.enabled && kind.is_color() && kind.components() == 3 {
                        // Brush colour: the full picker (hue ring, RGB/HSV, hex, recent colours).
                        crate::color_picker::channel_button(ui, ("brush", kind), kind, &mut entry.value.0, &mut state.recovery.prefs.recent_colors);
                    } else if entry.enabled {
                        channel_value(ui, kind, &mut entry.value);
                    }
                    if pick {
                        files::pick(
                            ui.ctx(),
                            Purpose::BrushChannel { channel: kind },
                            files::IMAGES,
                            false,
                            None,
                        );
                    }
                });
            if row
                .response
                .dnd_hover_payload::<ShelfDrag>()
                .is_some_and(|d| matches!(*d, ShelfDrag::Texture(_) | ShelfDrag::Starter(_)))
            {
                ui.painter().rect_stroke(
                    row.response.rect,
                    0.0,
                    egui::Stroke::new(1.5, theme::ACCENT()),
                    egui::StrokeKind::Inside,
                );
            }
            if let Some(d) = row.response.dnd_release_payload::<ShelfDrag>() {
                match *d {
                    ShelfDrag::Texture(i) => {
                        dropped = state.textures.items.get(i).map(|item| (kind, item.path.clone()));
                    }
                    ShelfDrag::Starter(i) => starter_dropped = Some((i, kind)),
                    _ => {}
                }
            }
        });
    }
    if material.textures.keys().any(|kind| material.channels.get(kind).is_some_and(|c| c.enabled)) {
        use subcraft_paint::MaterialMapping;
        ui.label(RichText::new("Image projection").strong());
        widgets::prop_row_reset(ui, "Mapping", &mut material.mapping, MaterialMapping::Mesh, |ui, v| {
            widgets::segmented_response(ui, v, &[(MaterialMapping::Mesh, "Mesh"), (MaterialMapping::BrushStamp, "Brush stamp")])
        });
        if material.mapping == MaterialMapping::BrushStamp {
            hint(
                ui,
                "Each dab stamps the whole image: it follows the brush and turns and scales with Angle, Size and jitter. Normal maps turn with the dab; Normal blend Detail keeps the normals already painted on this layer.",
            );
        } else {
            projection_editor(ui, &mut material.projection);
            let d = subcraft_paint::BrushMaterial::default();
            let r = ui.checkbox(&mut material.camera_projection, "Project from the view")
                .on_hover_text("Like a slide projector: the image is cast from the camera the stroke started in, whatever the model's UVs. Scale, rotation and offset place it on screen.");
            widgets::reset_on(ui, r, &mut material.camera_projection, d.camera_projection);
            let r = ui.checkbox(&mut material.texture_tiling, "Tile images")
                .on_hover_text("Off: paint only inside image coordinates 0–1");
            widgets::reset_on(ui, r, &mut material.texture_tiling, d.texture_tiling);
            hint(
                ui,
                "UV uses the model's UVs; planar / tri-planar use the same object frame as fill layers. Brush stamp makes the image follow each dab instead.",
            );
        }
    }
    if material.channels.get(&subcraft_core::ChannelKind::Normal).is_some_and(|c| c.enabled) {
    widgets::prop_row_reset(ui, "Normal blend", &mut material.normal_blend, NormalPaintBlend::Replace, |ui, v| {
        ui.add_enabled_ui(!mask_target, |ui| {
            widgets::segmented_response(
                ui,
                v,
                &[
                    (NormalPaintBlend::Replace, "Replace"),
                    (NormalPaintBlend::Detail, "Detail"),
                ],
            )
        }).inner
    });
    hint(
        ui,
        "Detail combines with normals already painted on this layer. Alt+click nrm to paint only normals.",
    );
    // The brush settings above only mix with this layer; the layers below are mixed in by the
    // layer's own Normal blend, whose default (Normal Map Detail, as in Painter) keeps their
    // bumps. Say so where people look for it, with the one-click fix (issue #611).
    if !mask_target && let Some(layer) = state.session.selected_layer() {
        let mode = layer.blend_for(subcraft_core::ChannelKind::Normal).mode;
        if layers_below_show_through(mode) {
            hint(ui, &format!("This layer's Normal blend is {}: what you paint adds to the bumps of the layers below. Set it to Normal to cover them.", mode.label()));
            if quiet_button(ui, crate::icons::STACK, "Cover the layers below")
                .on_hover_text("Set this layer's Normal channel blend mode to Normal (the Layers panel shows it with Channel set to Normal)")
                .clicked()
            {
                cover_below = Some(layer.id);
            }
        }
    }
    }
    let now = ui.input(|i| i.time);
    if let Some(layer) = cover_below
        && let Err(e) = state.session.execute(Command::SetBlendMode { layer, channel: subcraft_core::ChannelKind::Normal, mode: subcraft_doc::BlendMode::Normal })
    {
        state.set_status(e.to_string(), now);
    }
    if material != original
        && let Err(e) = state.session.execute(Command::SetBrushMaterial(material))
    {
        state.set_status(e.to_string(), now);
    }
    if let Some((index, channel)) = starter_dropped {
        state.asset_preview.queue_brush(&state.session, index, channel);
    }
    if let Some((channel, path)) = dropped {
        match state.session.set_brush_channel_image(channel, &path) {
            Ok(()) => {
                state.set_status(
                    format!("Brush {} image assigned", channel.display_name()),
                    now,
                );
            }
            Err(e) => {
                state.set_status(e, now);
            }
        }
    }
}
