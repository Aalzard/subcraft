//! Properties of the selected layer: name, fill channels + projection, mask and its effects.

use crate::i18n::tr;
use std::sync::Arc;

use egui::{RichText, Ui};
use subcraft_app::Command;
use subcraft_core::{ChannelKind, ChannelValue, MeshMapKind};
use subcraft_doc::{
    FillChannel, FillSource, Generator, GeneratorKind, LayerContent, Levels, MaskEffect, MaskEffectKind, ProceduralKind,
    PartMask, ProceduralParams, Projection, ProjectionMode,
};

use crate::icons;
use crate::state::UiState;
use crate::theme::{self, ACCENT, TEXT_DIM, TEXT_FAINT, VALUE_W};
use crate::widgets::{channel_value, empty_state, fill_width, hint, icon_button, panel, primary_button, prop_row, prop_row_reset, check_row_reset, secondary_button, section, section_with, segmented_response, slider_row_reset};

/// Properties is context-sensitive like Substance Painter's: while a paint layer (or a paint
/// effect) is the target, or the brush settings were asked for, it shows the brush settings; any
/// other layer shows its own properties.
pub fn shows_brush(state: &UiState) -> bool {
    if !state.properties_hosts_brush {
        return false;
    }
    let session = &state.session;
    let paints_effect = matches!(session.brush.target, subcraft_paint::PaintTarget::ContentEffect(_));
    let paint_content = session.selected_layer().is_some_and(|l| l.kind() == subcraft_doc::LayerKind::Paint)
        && session.layer_target() == subcraft_app::LayerTarget::Content
        && session.selected_effect().is_none();
    state.brush_pinned || paint_content || paints_effect
}

/// The docked Properties tab. While the right-click popup over a view shows the same content, it
/// shows a note instead: drawing the widgets twice in one frame gave them the same ids, so both
/// copies took a click (QA 2026-11: a pen-pressure toggle clicked in the popup was flipped back
/// by the panel, and nothing changed).
pub fn show_docked(state: &mut UiState, ui: &mut Ui) {
    if state.view_props.is_some() {
        ui.add_space(8.0);
        ui.label(RichText::new(tr("Shown in the popup over the view (Esc closes it)")).color(TEXT_DIM()));
        return;
    }
    show(state, ui);
}

pub fn show(state: &mut UiState, ui: &mut Ui) {
    // The Pen tool before a path exists: what the next path is drawn with (stitches), above
    // whatever the selected layer shows.
    let on_path = state.session.selected_layer().is_some_and(|l| l.kind() == subcraft_doc::LayerKind::Path);
    if state.tool == crate::state::Tool::Pen && !on_path {
        let now = ui.input(|i| i.time);
        panel(ui, |ui| section(ui, "pen_tool", "Pen tool", true, |ui| crate::pen::tool_section(state, ui, now)));
    }
    if shows_brush(state) {
        super::brush::show(state, ui);
        return;
    }
    if super::effects::properties(state, ui) {
        return;
    }
    if state.session.layer_target() == subcraft_app::LayerTarget::Mask {
        super::mask::show(state, ui);
        return;
    }
    let now = ui.input(|i| i.time);
    let Some(layer) = state.session.selected_layer().cloned() else {
        panel(ui, |ui| empty_state(ui, icons::SLIDERS, "Select a layer to edit its properties."));
        return;
    };
    let mut cmds = Vec::new();
    let mut texture_drop: Option<(ChannelKind, std::path::PathBuf)> = None;
    let mut starter_drop = None;
    let mut alpha_drop = None;
    let id = layer.id;
    let channels = state.session.channels();
    let part_kind = layer.parts.as_ref().map_or(subcraft_core::PartKind::Connected, |p| p.kind);
    let mesh_parts = state.session.parts(part_kind).iter().filter(|p| p.materials.contains(&state.session.selected_texture_set().material_slot)).cloned().collect::<Vec<_>>();
    let mut picking = state.picking_parts;
    // The part whose row is under the cursor in the list: the 2D view highlights it.
    let mut hovered_part: Option<u32> = None;

    egui::ScrollArea::vertical().id_salt("props").auto_shrink([false, false]).show(ui, |ui| panel(ui, |ui| {
        // Painter's instance list: the source and every instance, each a jump to that layer.
        cmds.extend(super::layers::instance_section(&state.session, ui, id));
        // Name, with the layer type as an icon.
        ui.horizontal(|ui| {
            let icon = match &layer.content {
                LayerContent::Paint(p) if p.path.is_some() => icons::CURVE,
                LayerContent::Paint(_) => icons::PAINT_BRUSH,
                LayerContent::Fill(_) => icons::PAINT_BUCKET,
                LayerContent::Group(_) => icons::FOLDER_OPEN,
            };
            ui.label(RichText::new(icon).font(theme::font(18.0)).color(ACCENT()));
            fill_width(ui);
            let buf = match &mut state.rename {
                Some((lid, s)) if *lid == id => s,
                slot => {
                    *slot = Some((id, layer.name.clone()));
                    &mut slot.as_mut().expect("just set").1
                }
            };
            let r = ui.add(egui::TextEdit::singleline(buf).font(theme::font_strong(14.0)).margin(egui::vec2(8.0, 5.0)).desired_width(f32::INFINITY));
            if r.lost_focus() && *buf != layer.name && !buf.trim().is_empty() {
                cmds.push(Command::Rename { layer: id, name: buf.trim().to_string() });
            } else if !r.has_focus() && *buf != layer.name {
                // The name changed under the field (Undo, the Layers panel, PhotoCraft): follow
                // it, or the next focus change would push the old name back as a new rename.
                *buf = layer.name.clone();
            }
        });

        ui.add_space(8.0);

        let mut part_cmds = Vec::new();
        let mut part_head = Vec::new();
        section_with(
            ui,
            "parts",
            "Parts",
            layer.parts.is_some(),
            |ui| {
                if let Some(p) = &layer.parts {
                    if icon_button(ui, icons::TRASH, "Show on the whole model again").clicked() {
                        part_head.push(Command::SetParts { layer: id, parts: None });
                    }
                    let (icon, tip) = if p.enabled { (icons::EYE, "Ignore parts (show everywhere)") } else { (icons::EYE_SLASH, "Use parts again") };
                    if icon_button(ui, icon, tip).clicked() {
                        part_head.push(Command::SetParts { layer: id, parts: Some(PartMask { enabled: !p.enabled, ..p.clone() }) });
                    }
                }
            },
            |ui| {
                let label = if picking { format!("{}  Done picking", icons::CHECK) } else { format!("{}  Pick parts in the 3D view", icons::CURSOR) };
                let pick = if picking { primary_button(ui, label) } else { secondary_button(ui, label) };
                if pick.clicked() {
                    picking = !picking;
                }
                match &layer.parts {
                    None => hint(ui, tr("Show this layer only on some pieces of the model (a blade, a handle…): pick them, then paint or fill as usual.")),
                    Some(p) => {
                        let shown = mesh_parts.iter().filter(|m| p.parts.contains(&m.id)).count();
                        let state_text = if p.enabled { format!("Visible on {shown} of {} parts.", mesh_parts.len()) } else { "Off: the layer shows everywhere.".into() };
                        hint(ui, &state_text);
                        ui.horizontal(|ui| {
                            let all: std::collections::BTreeSet<u32> = mesh_parts.iter().map(|m| m.id).collect();
                            if ui.small_button(tr("All")).clicked() {
                                part_cmds.push(Command::SetParts { layer: id, parts: Some(PartMask::for_kind(part_kind, all.clone())) });
                            }
                            if ui.small_button(tr("None")).clicked() {
                                part_cmds.push(Command::SetParts { layer: id, parts: Some(PartMask::for_kind(part_kind, [])) });
                            }
                            if ui.small_button(tr("Invert")).clicked() {
                                let inv = all.difference(&p.parts).copied();
                                part_cmds.push(Command::SetParts { layer: id, parts: Some(PartMask::for_kind(part_kind, inv)) });
                            }
                        });
                        egui::ScrollArea::vertical().id_salt("part-list").max_height(160.0).min_scrolled_height(0.0).show(ui, |ui| {
                            // Press a box and drag over others to give them the same state (Painter);
                            // Alt+click keeps only that row.
                            let drag_id = egui::Id::new("part-list-drag");
                            let (down, released, alt) = ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_released(), i.modifiers.alt));
                            let mut drag: Option<bool> = ui.data(|d| d.get_temp(drag_id));
                            if !down && !released {
                                drag = None;
                            }
                            for m in &mesh_parts {
                                let was = p.parts.contains(&m.id);
                                let mut on = was;
                                let r = ui.checkbox(&mut on, format!("{}  ·  {} triangles", m.name, m.triangles))
                                    .on_hover_text("Drag over several boxes to set them together · Alt+click: only this one");
                                if r.contains_pointer() {
                                    hovered_part = Some(m.id);
                                }
                                if alt {
                                    if r.clicked() {
                                        part_cmds.push(Command::SetParts { layer: id, parts: Some(PartMask::for_kind(part_kind, [m.id])) });
                                    }
                                    continue;
                                }
                                if drag.is_none() && down && r.is_pointer_button_down_on() {
                                    drag = Some(!was);
                                }
                                // While a drag runs it sets the rows; the click that ends it must not toggle back.
                                let want = match drag {
                                    Some(target) if r.contains_pointer() => target,
                                    Some(_) => was,
                                    None => on,
                                };
                                if want != was {
                                    let mut next = p.clone();
                                    if want {
                                        next.parts.insert(m.id);
                                    } else {
                                        next.parts.remove(&m.id);
                                    }
                                    next.enabled = true;
                                    part_cmds.push(Command::SetParts { layer: id, parts: Some(next) });
                                }
                            }
                            match drag {
                                Some(target) => ui.data_mut(|d| { d.insert_temp(drag_id, target); }),
                                None => ui.data_mut(|d| { d.remove::<bool>(drag_id); }),
                            }
                        });
                    }
                }
                if mesh_parts.len() == 1 && part_kind == subcraft_core::PartKind::Connected {
                    hint(ui, tr("This texture set has one connected piece. Use UV islands in Parts for smaller regions."));
                }
            },
        );
        cmds.extend(part_head);
        cmds.extend(part_cmds);

        // Procedural material (ADR-0047): the layer's exposed parameters, above its own content.
        if layer.material.is_some() {
            super::material_params::section(ui, &layer, &mut cmds);
        }
        // Graph material (`.sbsar`): the graph's parameters, rendered in the background.
        if layer.graph.is_some() && matches!(layer.content, LayerContent::Fill(_)) {
            super::graph_params::section(state, ui, &layer, now);
        }

        match &layer.content {
            LayerContent::Paint(p) if p.path.is_some() => {
                let path = state.pen.preview(&state.session).cloned().unwrap_or_else(|| p.path.as_ref().unwrap().clone());
                section(ui, "pen", tr("Editable pen path"), true, |ui| crate::pen::properties(state, ui, &path, now));
            }
            LayerContent::Paint(p) => {
                section(ui, "paint", tr("Paint layer"), true, |ui| {
                    if p.channels.is_empty() {
                        hint(ui, tr("Empty. Paint in the viewport with the Brush tool."));
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            for k in p.channels.keys() {
                                crate::widgets::badge(ui, k.display_name(), TEXT_DIM());
                            }
                        });
                    }
                    if !p.channels.is_empty() && p.text.is_none() {
                        let size = state.session.scene().mesh.bounds.extent().max_element().max(1e-6);
                        let key = ui.id().with("world_blur_radius");
                        let mut radius = ui.data_mut(|d| *d.get_temp_mut_or(key, size * 0.05));
                        prop_row(ui, "World blur", |ui| {
                            ui.add(egui::DragValue::new(&mut radius).range(size * 0.001..=size * 0.5).speed(size * 0.002).max_decimals(3))
                                .on_hover_text("Blur radius in model units over the surface, so it is even where the UVs stretch. Does not cross hard edges.");
                            if ui.button("Blur").on_hover_text("Blur this layer's painted channels in world space (one undo step; Normal paint is left alone)").clicked() {
                                match state.session.world_blur_layer(id, radius) {
                                    Ok(()) => state.set_status("World-space blur applied", now),
                                    Err(e) => state.set_status(format!("World-space blur: {e}"), now),
                                }
                            }
                        });
                        ui.data_mut(|d| d.insert_temp(key, radius));
                    }
                });
            }
            LayerContent::Group(g) => {
                section(ui, "folder", tr("Folder"), true, |ui| {
                    ui.label(RichText::new(format!("{} layers inside", g.children.len())).color(TEXT_DIM()));
                });
            }
            LayerContent::Fill(f) => {
                block_header(ui, tr("Fill"));
                {
                    let mut proj = f.projection;
                    if fill_properties(ui, &mut proj) {
                        cmds.push(Command::SetFillProjection { layer: id, projection: proj });
                    }
                    if proj.mode == ProjectionMode::Warp {
                        crate::warp_view::settings_ui(ui, &mut state.warp);
                        let selection: &[usize] = if state.warp.layer == Some(id) { &state.warp.selection } else { &[] };
                        if let Some(reset) = crate::warp_view::reset_ui(ui, &proj, selection) {
                            cmds.push(Command::SetFillProjection { layer: id, projection: reset });
                        }
                    }
                    if proj.has_transform3() {
                        crate::projection_gizmo::settings_ui(ui, &mut state.gizmo);
                    }
                }
                block_header(ui, tr("Material"));
                {
                let states: Vec<_> = channels.iter().map(|k| (*k, f.channels.get(k).is_some_and(|c| c.enabled))).collect();
                let addable: Vec<ChannelKind> = ADDABLE_CHANNELS.into_iter().filter(|k| !channels.contains(k)).collect();
                match material_buttons(ui, &states, &addable) {
                    Some(ChannelAction::Toggle(channel, solo)) => cmds.push(Command::ToggleFillChannel { layer: id, effect: None, channel, solo }),
                    Some(ChannelAction::Add(channel)) => cmds.push(Command::AddFillChannel { layer: id, channel }),
                    None => {}
                }
                hint(ui, tr("Tip: drag a texture from Shelf › Textures onto a channel below."));
                let anchor_index = subcraft_doc::AnchorIndex::build(&state.session.selected_texture_set().layers);
                for kind in &channels {
                    let mut ch = f.channels.get(kind).cloned().unwrap_or(FillChannel::disabled(FillSource::uniform(kind.default_paint_value())));
                    if !ch.enabled { continue; }
                    let mut changed = false;
                    let mut pick_image = false;
                    let row = crate::widgets::card(ui, theme::channel_accent(*kind), |ui| {
                    ui.horizontal(|ui| {
                        // The channel's image slot: its texture, or an empty "+" box to click or drop on.
                        let bitmap = match ch.source { FillSource::Bitmap { resource } => Some(resource), _ => None };
                        if map_slot(ui, state, bitmap, *kind).clicked() { pick_image = true; }
                        ui.label(RichText::new(kind.display_name()).font(theme::font_strong(13.0)).color(theme::TEXT()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let current = match ch.source {
                                FillSource::Uniform { .. } => 0,
                                FillSource::Procedural { .. } => 1,
                                FillSource::MeshMap { .. } => 2,
                                FillSource::Bitmap { .. } => 3,
                                FillSource::Anchor { .. } => 4,
                            };
                            let mut sel = current;
                            egui::ComboBox::from_id_salt(("src", *kind))
                                .width(110.0)
                                .selected_text(["Uniform", "Procedural", "Mesh map", "Image", "Anchor"][current])
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut sel, 0, tr("Uniform"));
                                    ui.selectable_value(&mut sel, 1, tr("Procedural"));
                                    ui.selectable_value(&mut sel, 2, tr("Mesh map"));
                                    ui.selectable_value(&mut sel, 3, tr("Image"));
                                    ui.selectable_value(&mut sel, 4, tr("Anchor")).on_hover_text(tr("A channel or mask captured by an anchor point in a lower layer"));
                                });
                            if sel != current {
                                match sel {
                                    0 => ch.source = FillSource::uniform(kind.default_paint_value()),
                                    1 => {
                                        ch.source = FillSource::Procedural {
                                            params: ProceduralParams::new(ProceduralKind::Clouds),
                                            low: ChannelValue::scalar(0.0),
                                            high: ChannelValue::scalar(1.0),
                                        }
                                    }
                                    2 => ch.source = FillSource::MeshMap { map: MeshMapKind::AmbientOcclusion },
                                    4 => {
                                        let candidates = anchor_index.candidates(subcraft_doc::RefSite::Fill { layer: id, channel: *kind });
                                        let input = super::anchor::default_input(&candidates, *kind)
                                            .unwrap_or_else(|| subcraft_doc::AnchorInput::new(subcraft_core::EffectId::nil(), *kind));
                                        ch.source = FillSource::Anchor { input };
                                    }
                                    // Picked after the layout closure (needs the session).
                                    _ => pick_image = true,
                                }
                                changed |= sel != 3;
                            }
                        });
                    });
                    crate::widgets::card_header_rule(ui);
                    if let FillSource::Anchor { input } = &mut ch.source {
                        let mut pick = Some(*input);
                        if super::anchor::picker(ui, &anchor_index, subcraft_doc::RefSite::Fill { layer: id, channel: *kind }, &mut pick, None, &channels, *kind)
                            && let Some(p) = pick
                        {
                            *input = p;
                            changed = true;
                        }
                        hint(ui, tr("Reads the anchor's value and coverage. Color and gray convert automatically."));
                    }
                    let (c, p) = source_controls(ui, state, *kind, &mut ch);
                    changed |= c;
                    pick_image |= p;
                    if pick_image {
                        let purpose = crate::files::Purpose::FillChannel { layer: id, channel: *kind };
                        crate::files::pick(ui.ctx(), purpose, crate::files::IMAGES, false, None);
                    }
                    });
                    // Drag a texture from Shelf → Textures onto this row to use it here.
                    let is_texture = |d: &crate::panels::shelf::ShelfDrag| matches!(d, crate::panels::shelf::ShelfDrag::Texture(_)|crate::panels::shelf::ShelfDrag::Starter(_)) || (matches!(d, crate::panels::shelf::ShelfDrag::Alpha(_)) && !matches!(kind, ChannelKind::Normal | ChannelKind::CoatNormal));
                    if row.response.dnd_hover_payload::<crate::panels::shelf::ShelfDrag>().is_some_and(|d| is_texture(&d)) {
                        ui.painter().rect_stroke(row.response.rect, 0.0, egui::Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
                    }
                    // A file dragged in from the system file browser onto this channel's row.
                    let over_row = ui.ctx().input(|i| i.pointer.latest_pos()).is_some_and(|p| row.response.rect.contains(p));
                    if over_row && ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
                        ui.painter().rect_stroke(row.response.rect, 0.0, egui::Stroke::new(1.5, ACCENT()), egui::StrokeKind::Inside);
                    }
                    if over_row && let Some(path) = ui.ctx().input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())).filter(|p| !p.as_os_str().is_empty()) {
                        state.drops_taken = true;
                        texture_drop = Some((*kind, path));
                    }
                    if let Some(d) = row.response.dnd_release_payload::<crate::panels::shelf::ShelfDrag>() {
                        match *d {
                            crate::panels::shelf::ShelfDrag::Texture(i)=>if let Some(path)=state.textures.items.get(i).map(|t|t.path.clone()) {texture_drop=Some((*kind,path));},
                            crate::panels::shelf::ShelfDrag::Starter(i)=>starter_drop=Some((i,*kind)),
                            // An alpha from the Shelf: its picture becomes this channel's image.
                            crate::panels::shelf::ShelfDrag::Alpha(i)=>alpha_drop=Some((i,*kind)),
                            _=>{},
                        }
                    }
                    if changed {
                        cmds.push(Command::SetFillChannel { layer: id, channel: *kind, fill: ch });
                    }
                }
                }
            }
        }

        // A fill or folder without parameters can get some: offered (closed) below its content,
        // so the layer's own settings stay where they were.
        if layer.material.is_none() && matches!(layer.content, LayerContent::Fill(_) | LayerContent::Group(_)) {
            super::material_params::section(ui, &layer, &mut cmds);
        }

        let mut head_cmds = Vec::new();
        section_with(
            ui,
            "mask",
            "Mask",
            true,
            |ui| {
                if let Some(mask) = &layer.mask {
                    if icon_button(ui, icons::TRASH, "Remove mask").clicked() {
                        head_cmds.push(Command::RemoveMask(id));
                    }
                    let (icon, tip) = if mask.enabled { (icons::EYE, "Disable mask") } else { (icons::EYE_SLASH, "Enable mask") };
                    if icon_button(ui, icon, tip).clicked() {
                        head_cmds.push(Command::SetMaskEnabled { layer: id, enabled: !mask.enabled });
                    }
                }
            },
            |ui| match &layer.mask {
                None => {
                    hint(ui, tr("Masks hide parts of the layer. Start white (all visible) or black (all hidden)."));
                    ui.horizontal(|ui| {
                        if secondary_button(ui, tr("Add white mask")).clicked() {
                            cmds.push(Command::AddMask { layer: id, white: true });
                        }
                        if secondary_button(ui, tr("Add black mask")).clicked() {
                            cmds.push(Command::AddMask { layer: id, white: false });
                        }
                    });
                }
                Some(mask) => {
                    hint(ui, tr("Paint the mask with the mask toggle in the tool strip, or stack generators below."));
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                        let mut add = |ui: &mut Ui, label: &str, kind: MaskEffectKind| {
                            if ui.add(egui::Button::new(RichText::new(format!("{}  {label}", icons::PLUS)).font(theme::font(12.0)))).clicked() {
                                cmds.push(Command::AddMaskEffect { layer: id, kind });
                            }
                        };
                        add(ui, "Edges", MaskEffectKind::Generator(Generator::new(GeneratorKind::Edges)));
                        add(ui, "Dirt", MaskEffectKind::Generator(Generator::new(GeneratorKind::Cavity)));
                        add(ui, "Ambient Occlusion", MaskEffectKind::Generator(Generator::new(GeneratorKind::AmbientOcclusion)));
                        add(ui, "Directional", MaskEffectKind::Generator(Generator::new(GeneratorKind::Directional)));
                        add(ui, "Gradient", MaskEffectKind::Generator(Generator::new(GeneratorKind::PositionGradient)));
                        add(
                            ui,
                            "Noise",
                            MaskEffectKind::Fill { value: 1.0, procedural: Some(ProceduralParams::new(ProceduralKind::Grunge)), projection: Projection::default() },
                        );
                        add(ui, "Levels", MaskEffectKind::Levels(Levels::default()));
                        add(ui, "Invert", MaskEffectKind::Invert);
                        add(ui, "Compare Mask", MaskEffectKind::Compare(Default::default()));
                        add(ui, "ID Color", MaskEffectKind::IdColor(Default::default()));
                        super::effects::add_mask_filters(ui, id, &mut cmds);
                        ui.menu_button(tr("Anchor"), |ui| {
                            let index = subcraft_doc::AnchorIndex::build(&state.session.selected_texture_set().layers);
                            super::effects::add_mask_anchor_items(ui, id, &index, &mut cmds);
                        });
                        if ui.add(egui::Button::new(RichText::new(format!("{}  Image", icons::PLUS)).font(theme::font(12.0))))
                            .on_hover_text(tr("A black & white image or a logo with transparency"))
                            .clicked()
                        {
                            crate::files::pick(ui.ctx(), crate::files::Purpose::AddMaskImage { layer: id }, crate::files::IMAGES, false, None);
                        }
                    });
                    ui.add_space(6.0);
                    for e in mask.effects.iter().rev() {
                        ui.push_id(e.id, |ui| effect_editor(ui, state, id, e, &mut cmds));
                    }
                }
            },
        );
        cmds.extend(head_cmds);
    }));
    state.uv_parts.list_hover = hovered_part;
    if picking != state.picking_parts {
        state.picking_parts = picking;
        if picking {
            state.set_status("Click parts in the 3D view to show or hide this layer there. Esc when done.", now);
        }
    }
    state.run(cmds, now);
    if let Some((i,channel))=starter_drop {state.asset_preview.queue(&state.session,i,Some((id,channel)));}
    if let Some((i, channel)) = alpha_drop
        && let Some(alpha) = state.library.alphas.get(i).cloned()
    {
        match state.session.set_fill_channel_alpha(id, channel, &alpha) {
            Ok(()) => state.set_status(format!("{} now uses {}", channel.display_name(), alpha.name), now),
            Err(e) => state.set_status(format!("Alpha: {e}"), now),
        }
    }
    if let Some((channel, path)) = texture_drop {
        match state.session.set_fill_channel_image(id, channel, &path) {
            Ok(()) => state.set_status(
                format!("{} now uses {}", channel.display_name(), path.file_name().and_then(|n| n.to_str()).unwrap_or("the texture")),
                now,
            ),
            Err(e) => state.set_status(format!("Texture: {e}"), now),
        }
    }
}

/// The image slots of a filter that reads images (Gradient Dynamic's Gradient Source, Blur
/// Slope's custom noise, Non-uniform Blur's blur map, Color Match's source and target). A slot
/// holds an imported image or, except for Gradient Dynamic, an anchor point of the stack below
/// (`site`: where the slot's reference sits; `channel`: the channel a new reference reads).
/// Returns the slot whose image button was clicked; any other edit marks `changed`.
pub(crate) fn filter_image_row(
    ui: &mut Ui,
    state: &mut UiState,
    filter: &mut subcraft_doc::Filter,
    site: impl Fn(usize) -> subcraft_doc::RefSite,
    channel: ChannelKind,
    changed: &mut bool,
) -> Option<usize> {
    let mut pick = None;
    let slots = filter.image_slots();
    let anchored = slots.iter().any(|s| filter.slot_accepts_anchor(s.0));
    let index = if anchored { subcraft_doc::AnchorIndex::build(&state.session.selected_texture_set().layers) } else { Default::default() };
    let channels: Vec<ChannelKind> = if anchored { state.session.selected_texture_set().channel_kinds().collect() } else { Vec::new() };
    let several = slots.len() > 1;
    for (slot, label, source) in slots {
        if several {
            ui.label(RichText::new(if slot == 0 { "Source color input" } else { "Target color input" }).small().color(TEXT_DIM()));
        }
        match source.and_then(subcraft_doc::ImageSource::resource) {
            Some(id) => {
                if image_row(ui, state, id) {
                    pick = Some(slot);
                }
                if ui.small_button(tr("Remove image")).clicked() && filter.set_image(slot, None) {
                    *changed = true;
                }
            }
            None => {
                // Literals, so the translation check sees each text.
                let text = match label {
                    "Choose noise image…" => tr("Choose noise image…"),
                    "Choose blur map image…" => tr("Choose blur map image…"),
                    "Choose source color image…" => tr("Choose source color image…"),
                    "Choose target color image…" => tr("Choose target color image…"),
                    _ => tr("Choose gradient image…"),
                };
                if secondary_button(ui, text).clicked() {
                    pick = Some(slot);
                }
            }
        }
        if filter.slot_accepts_anchor(slot) {
            // Painter's image inputs also take an anchor point.
            let before = source.and_then(subcraft_doc::ImageSource::anchor);
            let mut input = before;
            let none = if before.is_some() { "No anchor" } else { "Or read an anchor point" };
            if super::anchor::picker(ui, &index, site(slot), &mut input, Some(none), &channels, channel) && input != before {
                *changed |= match input {
                    Some(i) => filter.set_anchor(slot, i),
                    None => filter.set_image(slot, None),
                };
            }
        }
    }
    pick
}

/// Painter's Use Custom Grunge for the generators with a breakup: an image slot replacing the
/// noise. Returns whether the image button was clicked.
fn custom_grunge_row(ui: &mut Ui, state: &mut UiState, g: &mut subcraft_doc::Generator, changed: &mut bool) -> bool {
    if !matches!(g.kind, GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::Cavity | GeneratorKind::Concave) {
        return false;
    }
    let mut pick = false;
    prop_row(ui, tr("Custom grunge"), |ui| {
        match g.painter.and_then(|p| p.custom_grunge) {
            Some(id) => {
                if image_row(ui, state, id) {
                    pick = true;
                }
                if ui.small_button(tr("Remove image")).clicked() {
                    if let Some(p) = g.painter.as_mut() {
                        p.custom_grunge = None;
                    }
                    *changed = true;
                }
            }
            None => {
                if secondary_button(ui, tr("Choose image…")).on_hover_text(tr("An image replaces the breakup noise, projected over the model at the pattern size")).clicked() {
                    pick = true;
                }
            }
        }
    });
    pick
}

/// A linear colour row edited through an sRGB swatch, resetting to `default` (see [`crate::reset_row`]).
/// True when the colour changed.
pub(crate) fn linear_color_row(ui: &mut Ui, label: &str, c: &mut [f32; 3], default: [f32; 3]) -> bool {
    let before = *c;
    prop_row_reset(ui, label, c, default, |ui, c| {
        let mut srgb = subcraft_core::color::linear3_to_srgb(*c);
        let r = crate::color_picker::swatch_srgb(ui, &mut srgb);
        if r.changed() {
            *c = subcraft_core::color::srgb3_to_linear(srgb);
        }
        r
    });
    *c != before
}

/// A new seed for Painter's Random button: different on every click.
pub(crate) fn random_seed() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    (h.finish() % 100_000) as u32
}

/// Controls of a generator in a layer's content stack: kind, level and contrast, the breakup
/// seed and Invert.
pub(crate) fn content_generator_controls(ui: &mut Ui, state: &mut UiState, g: &mut subcraft_doc::Generator) -> bool {
    let mut changed = generator_kind_row(ui, state, g);
    if g.kind.uses_shape() {
        // The position, UV and conversion kinds have their own settings (an image for Grayscale
        // Conversion is picked on a mask generator; here it shows the one it has).
        return changed | shape_generator_controls(ui, state, g).0;
    }
    if g.kind == GeneratorKind::MaskBuilder {
        return changed | mask_builder_controls(ui, g);
    }
    changed |= level_controls(ui, g);
    changed |= painter_controls(ui, g);
    changed |= fiber_controls(ui, g);
    changed |= drip_controls(ui, g);
    let d = subcraft_doc::Generator::new(g.kind);
    changed |= prop_row_reset(ui, tr("Seed"), &mut g.noise.seed, d.noise.seed, |ui, seed| {
        let mut r = ui.add(egui::DragValue::new(seed).speed(1.));
        if ui.small_button(tr("Random")).on_hover_text(tr("Pick a new random seed")).clicked() {
            *seed = random_seed();
            r.mark_changed();
        }
        r
    }).changed();
    changed |= check_row_reset(ui, "", tr("Invert"), &mut g.invert, d.invert).changed();
    changed
}

/// Every generator a mask can hold, in the order the Generator dropdown and the Shelf list them.
pub fn all_generator_kinds() -> Vec<GeneratorKind> {
    [GeneratorKind::Edges, GeneratorKind::FiberGlass, GeneratorKind::Cavity, GeneratorKind::AmbientOcclusion, GeneratorKind::Concave, GeneratorKind::DrippingRust, GeneratorKind::Directional, GeneratorKind::PositionGradient, GeneratorKind::MaskEditor, GeneratorKind::MaskBuilder,
        GeneratorKind::Distance3D, GeneratorKind::LinearGradient3D, GeneratorKind::UvRandomColor, GeneratorKind::GrayscaleConversion,
        GeneratorKind::UvBorderDistance, GeneratorKind::UvChecker, GeneratorKind::UvTexelDensity]
        .into_iter().chain(MeshMapKind::ALL.into_iter().map(GeneratorKind::MeshMap)).collect()
}

/// The Generator dropdown entries: every kind, plus a "Mesh Map: ID n" for each additional ID
/// map (issue #733) that is baked in `extra_ids` or already chosen by `current`.
fn generator_kind_choices(current: GeneratorKind, extra_ids: &[MeshMapKind]) -> Vec<GeneratorKind> {
    let extra = MeshMapKind::EXTRA_IDS.into_iter()
        .filter(|k| extra_ids.contains(k) || current == GeneratorKind::MeshMap(*k))
        .map(GeneratorKind::MeshMap);
    all_generator_kinds().into_iter().chain(extra).collect()
}

/// The Generator dropdown of a generator mask effect. `state` gives the selected texture set's
/// additional ID maps.
fn generator_kind_row(ui: &mut Ui, state: &UiState, g: &mut subcraft_doc::Generator) -> bool {
    let extra_ids = state.session.extra_id_maps(state.session.selection().texture_set);
    let mut picked = None;
    prop_row(ui, tr("Generator"), |ui| {
        let items: Vec<(String, GeneratorKind)> = generator_kind_choices(g.kind, &extra_ids).into_iter().map(|k| (k.label().to_string(), k)).collect();
        picked = super::search_picker::picker(ui, "generator_kind", &g.kind.label(), "Search generators", &items).filter(|k| *k != g.kind);
    });
    if let Some(kind) = picked { g.set_kind(kind); }
    picked.is_some()
}

/// Controls of the position, UV and conversion generators. Returns whether anything changed and
/// whether the Grayscale Conversion image button was clicked.
fn shape_generator_controls(ui: &mut Ui, state: &mut UiState, g: &mut subcraft_doc::Generator) -> (bool, bool) {
    let mut s = g.shape_settings();
    let before = s;
    // Defaults: the settings a new generator of this kind starts with.
    let ds = subcraft_doc::Generator::new(g.kind).shape_settings();
    let mut pick = false;
    let point = |ui: &mut Ui, label: &'static str, p: &mut [f32; 3], d: [f32; 3]| {
        for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
            slider_row_reset(ui, &format!("{} {name}", tr(label)), &mut p[axis], d[axis], |v| egui::Slider::new(v, 0.0..=1.0));
        }
    };
    match g.kind {
        GeneratorKind::Distance3D => {
            point(ui, "Position", &mut s.point, ds.point);
            slider_row_reset(ui, tr("Radius"), &mut s.radius, ds.radius, |v| egui::Slider::new(v, 0.0..=2.0)).on_hover_text(tr("Length of the fade, as a share of the model's longest side"));
            slider_row_reset(ui, tr("Offset"), &mut s.offset, ds.offset, |v| egui::Slider::new(v, 0.0..=2.0)).on_hover_text(tr("Distance kept fully white before the fade starts"));
            slider_row_reset(ui, tr("Contrast"), &mut s.contrast, ds.contrast, |v| egui::Slider::new(v, 0.0..=1.0));
            hint(ui, tr("Positions are in the model's bounding box: 0 to 1 on each axis, like the colours of the Position map."));
        }
        GeneratorKind::LinearGradient3D => {
            slider_row_reset(ui, tr("Balance"), &mut s.balance, ds.balance, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Contrast"), &mut s.contrast, ds.contrast, |v| egui::Slider::new(v, 0.0..=1.0));
            point(ui, "3D Position Start", &mut s.start, ds.start);
            point(ui, "3D Position End", &mut s.end, ds.end);
            hint(ui, tr("Positions are in the model's bounding box: 0 to 1 on each axis, like the colours of the Position map."));
        }
        GeneratorKind::UvRandomColor => {
            prop_row_reset(ui, tr("Seed"), &mut s.seed, ds.seed, |ui, seed| {
                let mut r = ui.add(egui::DragValue::new(seed).speed(1.0));
                if ui.small_button(tr("Random")).clicked() {
                    *seed = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453) >> 8;
                    r.mark_changed();
                }
                r
            });
            slider_row_reset(ui, tr("Balance"), &mut s.balance, ds.balance, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Contrast"), &mut s.contrast, ds.contrast, |v| egui::Slider::new(v, 0.0..=1.0));
            hint(ui, tr("One random gray per UV island."));
        }
        GeneratorKind::UvBorderDistance => {
            slider_row_reset(ui, tr("Balance"), &mut s.balance, ds.balance, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Contrast"), &mut s.contrast, ds.contrast, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Smoothness"), &mut s.smoothness, ds.smoothness, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Distance"), &mut s.distance, ds.distance, |v| egui::Slider::new(v, 0.0..=subcraft_doc::ShapeSettings::MAX_BORDER_DISTANCE).suffix(" px"))
                .on_hover_text(tr("How far from a UV island border the falloff reaches"));
        }
        GeneratorKind::UvChecker => {
            let color = |ui: &mut Ui, label: &'static str, c: &mut [f32; 3], d: [f32; 3]| { linear_color_row(ui, tr(label), c, d); };
            prop_row_reset(ui, tr("Seed"), &mut s.seed, ds.seed, |ui, seed| {
                let mut r = ui.add(egui::DragValue::new(seed).speed(1.0));
                if ui.small_button(tr("Random")).clicked() {
                    *seed = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453) >> 8;
                    r.mark_changed();
                }
                r
            });
            prop_row_reset(ui, tr("Checker Color Mode"), &mut s.checker_random, ds.checker_random, |ui, v| {
                ui.selectable_value(v, false, tr("Uniform")) | ui.selectable_value(v, true, tr("Random"))
            });
            ui.add_enabled_ui(!s.checker_random, |ui| color(ui, "Checker Color", &mut s.checker_color, ds.checker_color));
            slider_row_reset(ui, tr("Checker Grid Tile"), &mut s.checker_tile, ds.checker_tile, |v| egui::Slider::new(v, 1.0..=64.0).integer());
            slider_row_reset(ui, tr("Checker Grid Opacity"), &mut s.grid_opacity, ds.grid_opacity, |v| egui::Slider::new(v, 0.0..=1.0));
            color(ui, "UV Borders Color", &mut s.border_color, ds.border_color);
            slider_row_reset(ui, tr("UV Borders Width"), &mut s.border_width, ds.border_width, |v| egui::Slider::new(v, 0.0..=16.0).suffix(" px"));
        }
        GeneratorKind::UvTexelDensity => {
            for (label, c, d) in [("Color Low", &mut s.density_low, ds.density_low), ("Color Medium", &mut s.density_medium, ds.density_medium), ("Color High", &mut s.density_high, ds.density_high)] {
                linear_color_row(ui, tr(label), c, d);
            }
            hint(ui, tr("Medium is where the texture spans the model's longest side once; Low and High are two octaves below and above."));
        }
        GeneratorKind::GrayscaleConversion => {
            match s.texture {
                Some(id) => {
                    if image_row(ui, state, id) {
                        pick = true;
                    }
                }
                None => {
                    if secondary_button(ui, tr("Choose image…")).clicked() {
                        pick = true;
                    }
                }
            }
            prop_row_reset(ui, tr("Grayscale type"), &mut s.grayscale, ds.grayscale, |ui, v| {
                egui::ComboBox::from_id_salt("grayscale_conversion_type").selected_text(v.label()).show_ui(ui, |ui| {
                    for t in subcraft_doc::GrayscaleType::ALL {
                        ui.selectable_value(v, t, t.label());
                    }
                }).response
            });
            slider_row_reset(ui, tr("Balance"), &mut s.balance, ds.balance, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Contrast"), &mut s.contrast, ds.contrast, |v| egui::Slider::new(v, 0.0..=1.0));
            slider_row_reset(ui, tr("Tile"), &mut s.tile, ds.tile, |v| egui::Slider::new(v, 0.1..=32.0).logarithmic(true));
            slider_row_reset(ui, tr("Rotation"), &mut s.rotation, ds.rotation, |v| egui::Slider::new(v, -180.0..=180.0).suffix("\u{00b0}"));
            check_row_reset(ui, "", tr("Safe Rotation"), &mut s.safe_rotation, ds.safe_rotation).on_hover_text(tr("Rotation in 45 degree steps"));
        }
        _ => {}
    }
    let mut changed = false;
    changed |= check_row_reset(ui, "", tr("Invert"), &mut g.invert, false).changed();
    if s != before {
        g.shape = Some(s);
        changed = true;
    }
    (changed, pick)
}

/// The weave of a Fiber Glass Edge Wear (nothing for other kinds).
fn fiber_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    if g.kind != GeneratorKind::FiberGlass {
        return false;
    }
    use subcraft_doc::FiberSettings;
    let mut f = g.fiber_settings();
    let before = f;
    let d = FiberSettings::default();
    slider_row_reset(ui, tr("Fibre Amount"), &mut f.amount, d.amount, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("How strongly the woven glass mat frays the wear. 0 = plain edge wear."));
    slider_row_reset(ui, tr("Fibre Scale"), &mut f.scale, d.scale, |v| egui::Slider::new(v, FiberSettings::SCALE_RANGE).logarithmic(true))
        .on_hover_text(tr("Strands across the model's longest side (across the UV square without tri-planar)."));
    slider_row_reset(ui, tr("Fibre Irregularity"), &mut f.irregularity, d.irregularity, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("Uneven strand widths and loose strands. 0 = a perfect cloth."));
    check_row_reset(ui, "", tr("Use Triplanar"), &mut f.triplanar, d.triplanar)
        .on_hover_text(tr("The weave follows the model without seams. Off: it follows the UVs."));
    if f == before {
        return false;
    }
    g.fiber = Some(f);
    true
}

/// The rust border and the drips of a Dripping Rust (nothing for other kinds).
fn drip_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    if g.kind != GeneratorKind::DrippingRust {
        return false;
    }
    let mut s = g.drip_settings();
    let before = s;
    let d = subcraft_doc::DripSettings::default();
    slider_row_reset(ui, tr("Rust Contrast"), &mut s.contrast, d.contrast, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("How hard the border of the rust and the end of each drip are."));
    slider_row_reset(ui, tr("Drips Intensity"), &mut s.intensity, d.intensity, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("How strongly the streaks show under the rust. 0 = no drips."));
    slider_row_reset(ui, tr("Drips Smoothness"), &mut s.smoothness, d.smoothness, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("How much neighbouring streaks merge on their way down. 0 = thin, separate streaks."));
    slider_row_reset(ui, tr("Drips Length"), &mut s.length, d.length, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("How far the drips run down the surface, as a share of the model's height."));
    if s == before {
        return false;
    }
    g.drip = Some(s);
    true
}

/// Painter's Mask Builder: Seed, Level, Contrast, Invert, one slider per contribution, then one
/// group per contribution in the same order.
fn mask_builder_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    use subcraft_doc::MaskBuilder;
    let dg = subcraft_doc::Generator::new(GeneratorKind::MaskBuilder);
    let mut changed = prop_row_reset(ui, tr("Seed"), &mut g.noise.seed, dg.noise.seed, |ui, seed| {
        let mut r = ui.add(egui::DragValue::new(seed).speed(1.));
        if ui.small_button(tr("Random")).on_hover_text(tr("Pick a new random seed")).clicked() {
            *seed = random_seed();
            r.mark_changed();
        }
        r
    }).changed();
    changed |= slider_row_reset(ui, tr("Level"), &mut g.level, dg.level, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Shifts the whole mask towards white (more) or black (less).")).changed();
    let mut contrast = (1.0 - g.softness).clamp(0.0, 1.0);
    if slider_row_reset(ui, tr("Contrast"), &mut contrast, 0.0, |v| egui::Slider::new(v, 0.0..=1.0)).changed() {
        g.softness = 1.0 - contrast;
        changed = true;
    }
    changed |= check_row_reset(ui, "", tr("Invert"), &mut g.invert, dg.invert).changed();
    let mut b = g.builder_settings();
    let before = b;
    let d = MaskBuilder::default();
    let unit = |ui: &mut Ui, label: &'static str, v: &mut f32, d: f32| { slider_row_reset(ui, tr(label), v, d, |v| egui::Slider::new(v, 0.0..=1.0)); };
    let scale = |ui: &mut Ui, v: &mut f32, d: f32| { slider_row_reset(ui, tr("Scale"), v, d, |v| egui::Slider::new(v, MaskBuilder::SCALE_RANGE).logarithmic(true)); };
    let invert = |ui: &mut Ui, label: &'static str, v: &mut bool, d: bool| { check_row_reset(ui, "", tr(label), v, d); };
    unit(ui, "Grunge", &mut b.grunge, d.grunge);
    unit(ui, "AO", &mut b.ao, d.ao);
    unit(ui, "Curvature", &mut b.curvature, d.curvature);
    unit(ui, "Top/Down Gradient", &mut b.gradient, d.gradient);
    unit(ui, "World Space Normal", &mut b.world_normal, d.world_normal);
    ui.add_enabled_ui(b.grunge > 0.0 || b.ao > 0.0 || b.curvature > 0.0, |ui| {
        slider_row_reset(ui, tr("Scratches"), &mut b.scratches, d.scratches, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Needs Grunge, AO or Curvature above 0."));
    });
    unit(ui, "Scatter", &mut b.scatter, d.scatter);
    editor_group(ui, "Grunge", |ui| {
        scale(ui, &mut b.grunge_scale, d.grunge_scale);
        invert(ui, "Invert", &mut b.grunge_invert, d.grunge_invert);
    });
    editor_group(ui, "Ambient Occlusion", |ui| {
        unit(ui, "Range", &mut b.ao_range, d.ao_range);
        unit(ui, "Contrast", &mut b.ao_contrast, d.ao_contrast);
        unit(ui, "Noisiness", &mut b.ao_noisiness, d.ao_noisiness);
        invert(ui, "Invert", &mut b.ao_invert, d.ao_invert);
    });
    editor_group(ui, "Curvature", |ui| {
        unit(ui, "Convex Range", &mut b.convex_range, d.convex_range);
        unit(ui, "Convex Contrast", &mut b.convex_contrast, d.convex_contrast);
        invert(ui, "Convex Invert", &mut b.convex_invert, d.convex_invert);
        unit(ui, "Concave Range", &mut b.concave_range, d.concave_range);
        unit(ui, "Concave Contrast", &mut b.concave_contrast, d.concave_contrast);
        invert(ui, "Concave Invert", &mut b.concave_invert, d.concave_invert);
        unit(ui, "Level Boost", &mut b.curvature_boost, d.curvature_boost);
        unit(ui, "Noisiness", &mut b.curvature_noisiness, d.curvature_noisiness);
    });
    editor_group(ui, "Gradient", |ui| {
        unit(ui, "Range", &mut b.gradient_range, d.gradient_range);
        unit(ui, "Contrast", &mut b.gradient_contrast, d.gradient_contrast);
        invert(ui, "Invert", &mut b.gradient_invert, d.gradient_invert);
    });
    editor_group(ui, "World Space Normal", |ui| {
        for (i, label) in ["Top Intensity", "Bottom Intensity", "Front Intensity", "Back Intensity", "Right Intensity", "Left Intensity"].into_iter().enumerate() {
            unit(ui, label, &mut b.normal[i], d.normal[i]);
        }
        hint(ui, tr("Top is +Y, Front is +X, Right is +Z."));
    });
    editor_group(ui, "Scratches", |ui| {
        unit(ui, "Amount", &mut b.scratches_amount, d.scratches_amount);
        scale(ui, &mut b.scratches_scale, d.scratches_scale);
    });
    editor_group(ui, "Scatter", |ui| {
        scale(ui, &mut b.scatter_scale, d.scatter_scale);
        unit(ui, "Density", &mut b.scatter_density, d.scatter_density);
        unit(ui, "Size", &mut b.scatter_size, d.scatter_size);
        unit(ui, "Size Variation", &mut b.scatter_size_variation, d.scatter_size_variation);
        unit(ui, "Opacity Variation", &mut b.scatter_opacity_variation, d.scatter_opacity_variation);
    });
    if b != before {
        g.builder = Some(b);
        changed = true;
    }
    changed
}

/// A blending-mode dropdown row of a Mask Editor group.
fn editor_blend_row(ui: &mut Ui, id: &str, mode: &mut subcraft_doc::BlendMode, default: subcraft_doc::BlendMode) -> bool {
    let before = *mode;
    prop_row_reset(ui, tr("Blending Mode"), mode, default, |ui, mode| {
        egui::ComboBox::from_id_salt(("editor_blend", id)).selected_text(mode.label()).show_ui(ui, |ui| {
            for m in subcraft_doc::BlendMode::available_for_effect(false) {
                ui.selectable_value(mode, m, m.label());
            }
        }).response
    });
    *mode != before
}

fn editor_group<R>(ui: &mut Ui, title: &'static str, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    egui::CollapsingHeader::new(RichText::new(tr(title)).font(theme::font_strong(12.0)).color(theme::TEXT())).id_salt(("mask_editor_group", title)).default_open(false).show(ui, body).body_returned
}

/// Painter's Mask Editor: the four global controls, one opacity per contribution, then one
/// collapsible group per contribution in the same order. Returns whether anything changed and the
/// texture slot (0 = Texture, 1 = Texture 2) whose image button was clicked.
fn mask_editor_controls(ui: &mut Ui, state: &mut UiState, g: &mut subcraft_doc::Generator) -> (bool, Option<u8>) {
    use subcraft_doc::{CurvatureMode, EditorDirections, GrayscaleType, MaskEditor};
    let mut ed = g.editor_settings();
    let before = ed;
    let de = MaskEditor::default();
    let mut pick = None;
    let unit = |ui: &mut Ui, label: &'static str, v: &mut f32, d: f32| { slider_row_reset(ui, tr(label), v, d, |v| egui::Slider::new(v, 0.0..=1.0)); };
    let signed = |ui: &mut Ui, label: &'static str, v: &mut f32, d: f32| { slider_row_reset(ui, tr(label), v, d, |v| egui::Slider::new(v, -1.0..=1.0)); };
    let toggle = |ui: &mut Ui, label: &'static str, v: &mut bool, d: bool| { check_row_reset(ui, "", tr(label), v, d); };
    toggle(ui, "Global Invert", &mut ed.global_invert, de.global_invert);
    slider_row_reset(ui, tr("Global Blur"), &mut ed.global_blur, de.global_blur, |v| egui::Slider::new(v, 0.0..=MaskEditor::MAX_BLUR).suffix(" px"))
        .on_hover_text(tr("Blurs the blended contributions before Balance and Contrast (radius in texture pixels)."));
    unit(ui, "Global Balance", &mut ed.global_balance, de.global_balance);
    unit(ui, "Global Contrast", &mut ed.global_contrast, de.global_contrast);
    ui.add_space(4.0);
    unit(ui, "Texture Opacity", &mut ed.texture.opacity, de.texture.opacity);
    unit(ui, "Texture 2 Opacity", &mut ed.texture2.opacity, de.texture2.opacity);
    unit(ui, "Ambient Occlusion Opacity", &mut ed.occlusion.opacity, de.occlusion.opacity);
    unit(ui, "Curvature Opacity", &mut ed.curvature.opacity, de.curvature.opacity);
    unit(ui, "World Space Normal Opacity", &mut ed.world_normal.opacity, de.world_normal.opacity);
    unit(ui, "Position Gradient Opacity", &mut ed.position.opacity, de.position.opacity);
    unit(ui, "Thickness Opacity", &mut ed.thickness.opacity, de.thickness.opacity);
    ui.add_space(4.0);
    for (slot, title, texture, dtexture) in [(0u8, "Texture", &mut ed.texture, de.texture), (1, "Texture 2", &mut ed.texture2, de.texture2)] {
        editor_group(ui, title, |ui| {
            match texture.resource {
                Some(id) => { if image_row(ui, state, id) { pick = Some(slot); } }
                None => { if secondary_button(ui, tr("Choose image…")).clicked() { pick = Some(slot); } }
            }
            if texture.resource.is_some() && ui.small_button(tr("Remove image")).clicked() { texture.resource = None; }
            toggle(ui, "Invert", &mut texture.invert, dtexture.invert);
            prop_row_reset(ui, tr("Grayscale Conversion"), &mut texture.grayscale, dtexture.grayscale, |ui, v| {
                egui::ComboBox::from_id_salt(("editor_gray", slot)).selected_text(v.label()).show_ui(ui, |ui| {
                    for t in GrayscaleType::ALL { ui.selectable_value(v, t, t.label()); }
                }).response
            });
            editor_blend_row(ui, title, &mut texture.blend, dtexture.blend);
            slider_row_reset(ui, tr("Scale"), &mut texture.scale, dtexture.scale, |v| egui::Slider::new(v, 0.1..=32.0).logarithmic(true));
            signed(ui, "Contrast", &mut texture.contrast, dtexture.contrast);
            signed(ui, "Brightness", &mut texture.brightness, dtexture.brightness);
            toggle(ui, "Triplanar", &mut texture.triplanar, dtexture.triplanar);
            ui.add_enabled_ui(texture.triplanar, |ui| unit(ui, "Triplanar Contrast", &mut texture.triplanar_contrast, dtexture.triplanar_contrast));
            toggle(ui, "Non-Square Tiling", &mut texture.non_square, dtexture.non_square);
        });
    }
    editor_group(ui, "Ambient Occlusion", |ui| {
        toggle(ui, "Invert", &mut ed.occlusion.invert, de.occlusion.invert);
        editor_blend_row(ui, "ao", &mut ed.occlusion.blend, de.occlusion.blend);
        unit(ui, "Balance", &mut ed.occlusion.balance, de.occlusion.balance);
        unit(ui, "Contrast", &mut ed.occlusion.contrast, de.occlusion.contrast);
    });
    editor_group(ui, "Curvature", |ui| {
        toggle(ui, "Invert", &mut ed.curvature.invert, de.curvature.invert);
        editor_blend_row(ui, "curvature", &mut ed.curvature.blend, de.curvature.blend);
        prop_row_reset(ui, tr("Mode"), &mut ed.curvature.mode, de.curvature.mode, |ui, v| {
            egui::ComboBox::from_id_salt("editor_curvature_mode").selected_text(v.label()).show_ui(ui, |ui| {
                for m in CurvatureMode::ALL { ui.selectable_value(v, m, m.label()); }
            }).response
        });
        signed(ui, "Contrast", &mut ed.curvature.contrast, de.curvature.contrast);
        signed(ui, "Brightness", &mut ed.curvature.brightness, de.curvature.brightness);
    });
    for (title, group, dgroup) in [("World Space Normal", &mut ed.world_normal, de.world_normal), ("Position Gradient", &mut ed.position, de.position)] {
        editor_group(ui, title, |ui| {
            toggle(ui, "Invert", &mut group.invert, dgroup.invert);
            editor_blend_row(ui, title, &mut group.blend, dgroup.blend);
            unit(ui, "Balance", &mut group.balance, dgroup.balance);
            unit(ui, "Contrast", &mut group.contrast, dgroup.contrast);
            signed(ui, "Brightness", &mut group.brightness, dgroup.brightness);
            for ((axis, label), daxis) in group.axes.iter_mut().zip(EditorDirections::AXIS_LABELS).zip(dgroup.axes) {
                unit(ui, label, &mut axis.amount, daxis.amount);
            }
            for ((axis, label), daxis) in group.axes.iter_mut().zip(EditorDirections::AXIS_LABELS).zip(dgroup.axes) {
                ui.push_id((title, label), |ui| {
                    editor_group(ui, label, |ui| {
                        toggle(ui, "Invert", &mut axis.invert, daxis.invert);
                        editor_blend_row(ui, label, &mut axis.blend, daxis.blend);
                    });
                });
            }
        });
    }
    editor_group(ui, "Thickness", |ui| {
        toggle(ui, "Invert", &mut ed.thickness.invert, de.thickness.invert);
        signed(ui, "Contrast", &mut ed.thickness.contrast, de.thickness.contrast);
        signed(ui, "Brightness", &mut ed.thickness.brightness, de.thickness.brightness);
    });
    let changed = ed != before;
    if changed { g.editor = Some(ed); }
    (changed, pick)
}

/// Level / Softness / Breakup under Painter's names for the kinds Painter has: Dirt shows Dirt Level
/// and Dirt Contrast (more dirt to the right), Metal Edge Wear Wear Level and Wear Contrast,
/// Ambient Occlusion and mesh maps Balance and Contrast (Contrast 0 = the smooth map itself). The
/// stored values stay the threshold and softness, so older projects read the same.
fn level_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    let mut changed = false;
    let natural_edges = g.kind.is_edge_wear() && g.edge_spread.is_some();
    // Defaults: the values a new generator of this kind starts with.
    let d = subcraft_doc::Generator::new(g.kind);
    if g.kind.uses_painter_names() {
        // Edges' level already grows the wear; the occlusion/map thresholds grow the mask downwards.
        let inverted = !g.kind.is_edge_wear();
        let (level_label, level_tip, contrast_label, contrast_tip) = match g.kind {
            GeneratorKind::Cavity => (tr("Dirt Level"), "Amount of dirt: how far it creeps out of the occluded areas (Painter's Dirt Level).", tr("Dirt Contrast"), "Sharpness of the dirt's falloff: 0 = a soft gradient, 1 = a hard edge."),
            GeneratorKind::Edges | GeneratorKind::FiberGlass => (tr("Wear Level"), if natural_edges { "Amount of wear: how much of the Spread reach is worn (0 = none, 1 = all of it), and which baked convex detail shows (Painter's Wear Level)." } else { "Amount of wear on the baked convex edges (Painter's Wear Level)." }, tr("Wear Contrast"), "Sharpness of the wear boundary: 0 = soft, 1 = crisp."),
            _ => (tr("Balance"), "Shifts the map towards white (more mask) or black (less).", tr("Contrast"), "0 = the map itself, smooth; 1 = a hard threshold at the balance."),
        };
        let mut level = if inverted { 1.0 - g.level } else { g.level };
        let d_level = if inverted { 1.0 - d.level } else { d.level };
        if slider_row_reset(ui, level_label, &mut level, d_level, |v| egui::Slider::new(v, 0.0..=1.0).max_decimals(3)).on_hover_text(level_tip).changed() {
            g.level = if inverted { 1.0 - level } else { level };
            changed = true;
        }
        let mut contrast = (1.0 - g.softness).clamp(0.0, 1.0);
        let d_contrast = (1.0 - d.softness).clamp(0.0, 1.0);
        if slider_row_reset(ui, contrast_label, &mut contrast, d_contrast, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(contrast_tip).changed() {
            g.softness = (1.0 - contrast).max(0.001);
            changed = true;
        }
    } else {
        let (level, softness) = if g.kind == GeneratorKind::DrippingRust { (tr("Rust Spreading"), tr("Spreading Smoothness")) } else { (tr("Level"), tr("Softness")) };
        let tip = if g.kind == GeneratorKind::DrippingRust { "How far the rust spreads from the edges and cavities: 0 = no rust, 1 = nearly everywhere (Painter's Rust Spreading)." } else { "Threshold for the generator's source values." };
        changed |= slider_row_reset(ui, level, &mut g.level, d.level, |v| egui::Slider::new(v, 0.0..=1.0).max_decimals(3)).on_hover_text(tip).changed();
        changed |= slider_row_reset(ui, softness, &mut g.softness, d.softness, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    }
    let breakup = if matches!(g.kind, GeneratorKind::Cavity | GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::DrippingRust) { tr("Grunge Amount") } else { tr("Breakup") };
    changed |= slider_row_reset(ui, breakup, &mut g.noise_amount, d.noise_amount, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text("How much the grunge breaks the mask up (0 = smooth).").changed();
    changed
}

/// Substance Painter's extra generator controls that each kind actually uses ([`subcraft_doc::PainterControls`]):
/// Dirt has Edges masking and a grunge floor, natural edge wear has AO masking, Curvature weight and
/// Edges smoothness, and Grain speckles every kind except the plain curvature threshold. Untouched
/// generators keep `painter: None` (their exact older look); the first change stores the controls.
fn painter_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    if g.kind == GeneratorKind::DrippingRust {
        // Its own controls ([`drip_controls`]); it reads none of these.
        return false;
    }
    let natural_edges = g.kind.is_edge_wear() && g.edge_spread.is_some();
    let mut pc = g.painter.unwrap_or_default();
    let before = pc;
    let dpc = subcraft_doc::Generator::new(g.kind).painter.unwrap_or_default();
    if g.kind == GeneratorKind::Cavity {
        slider_row_reset(ui, tr("Edges Masking"), &mut pc.edges_masking, dpc.edges_masking, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text("Keeps dirt off convex edges (Painter's Dirt: Edges masking). Reads the baked curvature.");
        slider_row_reset(ui, tr("Grunge Floor"), &mut pc.grunge_floor, dpc.grunge_floor, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text("A faint layer of grunge over open surfaces where the dirt level leaves none, like Painter's dirt at higher Grunge Amount. Needs Grunge Amount above 0.");
    }
    if natural_edges {
        slider_row_reset(ui, tr("Ambient Occlusion Masking"), &mut pc.ao_masking, dpc.ao_masking, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text("Removes wear where the surface is occluded (Painter's Metal Edge Wear: Ambient Occlusion Masking). Reads the baked AO.");
        slider_row_reset(ui, tr("Curvature Weight"), &mut pc.curvature_weight, dpc.curvature_weight, |v| egui::Slider::new(v, 0.0..=2.0))
            .on_hover_text("Strength of the baked curvature detail next to the geometric edge band (Painter: Curvature Weight). 1 = default.");
        slider_row_reset(ui, tr("Edges Smoothness"), &mut pc.smoothness, dpc.smoothness, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text("Extra softening of the wear boundary (Painter: Edges Smoothness).");
    }
    if !g.kind.is_edge_wear() || natural_edges {
        if g.kind != GeneratorKind::AmbientOcclusion && !matches!(g.kind, GeneratorKind::MeshMap(_)) {
            check_row_reset(ui, "", tr("Grunge map"), &mut pc.grunge_map, dpc.grunge_map)
                .on_hover_text(tr("Break the mask up with the bundled photo-like dirt texture, as Painter's generators do. Off: a smooth procedural noise."));
        }
        slider_row_reset(ui, tr("Grain"), &mut pc.grain, dpc.grain, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text("Fine grain that chips wear and speckles dirt instead of smooth bands. Fades in with the grunge amount: 0 stays smooth.");
    }
    if pc == before {
        return false;
    }
    g.painter = Some(pc);
    true
}

/// The Curvature generator's mode and detail sizes ([`subcraft_doc::CurvatureDetail`]). Untouched
/// generators keep `curvature: None` (the baked map itself); the first change stores the settings.
/// R, G, B toggles of a `MeshMap` generator on a color map (ID, normals, position): which
/// channels the mask reads. Hidden for grayscale maps.
fn map_channel_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    let GeneratorKind::MeshMap(kind) = g.kind else { return false };
    if kind.components() != 3 {
        return false;
    }
    let mut channels = g.mesh_map_channels();
    let mut changed = false;
    prop_row(ui, tr("Channels"), |ui| {
        for (i, name) in ["R", "G", "B"].into_iter().enumerate() {
            changed |= ui.checkbox(&mut channels[i], name).on_hover_text(tr("Use this color channel of the map. With several checked, the brightest one counts.")).changed();
        }
    });
    if changed {
        g.map_channels = (channels != [true, false, false]).then_some(channels);
    }
    changed
}

fn curvature_controls(ui: &mut Ui, g: &mut subcraft_doc::Generator) -> bool {
    use subcraft_doc::{CurvatureDetail, CurvatureDetailMode};
    let mut d = g.curvature.unwrap_or_default();
    let before = d;
    let dd = CurvatureDetail::default();
    prop_row_reset(ui, tr("Mode"), &mut d.mode, dd.mode, |ui, v| {
        egui::ComboBox::from_id_salt("curvature_mode").selected_text(tr(v.label())).show_ui(ui, |ui| {
            for mode in CurvatureDetailMode::ALL {
                ui.selectable_value(v, mode, tr(mode.label()));
            }
        })
        .response
    })
    .on_hover_text("Both: the baked map (convex bright, concave dark). Edges only: convex edges on black. Cavities only: concave creases on black.");
    let max = CurvatureDetail::MAX_WEIGHT;
    slider_row_reset(ui, tr("Fine detail"), &mut d.fine, dd.fine, |v| egui::Slider::new(v, 0.0..=max))
        .on_hover_text("Weight of the baked curvature itself: small bevels and sharp edges. 1 = the map as baked.");
    slider_row_reset(ui, tr("Medium detail"), &mut d.medium, dd.medium, |v| egui::Slider::new(v, 0.0..=max))
        .on_hover_text("Weight of the curvature averaged over about 1/256 of the texture: wider bevels and grooves.");
    slider_row_reset(ui, tr("Coarse detail"), &mut d.coarse, dd.coarse, |v| egui::Slider::new(v, 0.0..=max))
        .on_hover_text("Weight of the curvature averaged over about 1/64 of the texture: large forms and broad rounded edges.");
    if d == before {
        return false;
    }
    g.curvature = Some(d);
    true
}

pub(crate) fn effect_editor(ui: &mut Ui, state: &mut UiState, layer: subcraft_core::LayerId, e: &Arc<MaskEffect>, cmds: &mut Vec<Command>) {
    let mut eff = (**e).clone();
    let default_name = eff.name == eff.kind.label();
    let mut changed = false;
    crate::widgets::card(ui, theme::ACCENT_DIM(), |ui| {
        ui.horizontal(|ui| {
            let (icon, tip) = if eff.visible { (icons::EYE, "Hide effect") } else { (icons::EYE_SLASH, "Show effect") };
            if icon_button(ui, icon, tip).clicked() {
                eff.visible = !eff.visible;
                changed = true;
            }
            ui.label(RichText::new(&eff.name).font(theme::font_strong(12.5)).color(if eff.visible { theme::TEXT() } else { TEXT_FAINT() }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, icons::X, "Remove effect").clicked() {
                    cmds.push(Command::RemoveMaskEffect { layer, effect: eff.id });
                }
            });
        });
        if eff.visible {
            let anchored = matches!(eff.kind, MaskEffectKind::Anchor | MaskEffectKind::AnchorRef { .. })
                || matches!(&eff.kind, MaskEffectKind::Generator(g) if g.accepts_input());
            let anchor_index = if anchored { subcraft_doc::AnchorIndex::build(&state.session.selected_texture_set().layers) } else { Default::default() };
            let channels: Vec<ChannelKind> = if anchored { state.session.selected_texture_set().channel_kinds().collect() } else { Vec::new() };
            let site = subcraft_doc::RefSite::Mask { layer, effect: eff.id };
            if !matches!(eff.kind, MaskEffectKind::Anchor) {
            let blend_before = eff.blend;
            let effect_id = eff.id;
            prop_row_reset(ui, tr("Blend"), &mut eff.blend, subcraft_doc::BlendMode::Normal, |ui, blend| {
                egui::ComboBox::from_id_salt(("effect_blend", effect_id)).selected_text(blend.label()).show_ui(ui, |ui| {
                    for mode in subcraft_doc::BlendMode::available_for_effect(false) {
                        ui.selectable_value(blend, mode, mode.label());
                    }
                }).response
            });
            changed |= eff.blend != blend_before;
            changed |= slider_row_reset(ui, tr("Opacity"), &mut eff.opacity, 1.0, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
            }
            match &mut eff.kind {
                MaskEffectKind::Anchor => {
                    prop_row(ui, tr("Name"), |ui| {
                        if anchor_name_field(ui, eff.id, &mut eff.name) {
                            changed = true;
                        }
                    });
                    super::anchor::anchor_info(ui, &anchor_index, eff.id, true);
                }
                MaskEffectKind::AnchorRef { input, levels } => {
                    let mut pick = Some(*input);
                    if super::anchor::picker(ui, &anchor_index, site, &mut pick, None, &channels, ChannelKind::Height) && let Some(p) = pick {
                        *input = p;
                        changed = true;
                    }
                    let mut use_levels = levels.is_some();
                    if ui.checkbox(&mut use_levels, tr("Levels")).changed() {
                        *levels = use_levels.then(Levels::default);
                        changed = true;
                    }
                    if let Some(l) = levels {
                        let dl = Levels::default();
                        changed |= slider_row_reset(ui, tr("In low"), &mut l.in_low, dl.in_low, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                        changed |= slider_row_reset(ui, tr("In high"), &mut l.in_high, dl.in_high, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                        changed |= slider_row_reset(ui, tr("Gamma"), &mut l.gamma, dl.gamma, |v| egui::Slider::new(v, 0.1..=4.0)).changed();
                        changed |= slider_row_reset(ui, tr("Out low"), &mut l.out_low, dl.out_low, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                        changed |= slider_row_reset(ui, tr("Out high"), &mut l.out_high, dl.out_high, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                    }
                    hint(ui, tr("Gray value of the anchor (color channels by luminance), times its coverage. Stack Levels or Invert above it to remap."));
                }
                MaskEffectKind::Generator(g) if g.kind == GeneratorKind::MaskEditor => {
                    changed |= generator_kind_row(ui, state, g);
                    let (edited, pick) = mask_editor_controls(ui, state, g);
                    changed |= edited;
                    if let Some(slot) = pick {
                        crate::files::pick(ui.ctx(), crate::files::Purpose::GeneratorTexture { layer, effect: e.id, slot }, crate::files::IMAGES, false, None);
                    }
                }
                MaskEffectKind::Generator(g) if g.kind == GeneratorKind::MaskBuilder => {
                    changed |= generator_kind_row(ui, state, g);
                    changed |= mask_builder_controls(ui, g);
                }
                MaskEffectKind::Generator(g) if g.kind.uses_shape() => {
                    changed |= generator_kind_row(ui, state, g);
                    let (edited, pick) = shape_generator_controls(ui, state, g);
                    changed |= edited;
                    if pick {
                        crate::files::pick(ui.ctx(), crate::files::Purpose::GeneratorTexture { layer, effect: e.id, slot: 2 }, crate::files::IMAGES, false, None);
                    }
                }
                MaskEffectKind::Generator(g) => {
                    changed |= generator_kind_row(ui, state, g);
                    // Defaults: what a new generator of this kind starts with.
                    let dg = subcraft_doc::Generator::new(g.kind);
                    if g.accepts_input() {
                        let mut input = g.input;
                        if super::anchor::picker(ui, &anchor_index, site, &mut input, Some("Baked mesh map"), &channels, ChannelKind::Height) {
                            g.input = input;
                            changed = true;
                        }
                        if g.input.is_some() {
                            hint(ui, tr("The anchor replaces the baked map this generator reads (curvature for Edges and Concave, occlusion for Dirt and Ambient Occlusion)."));
                        }
                    }
                    if matches!(g.kind, GeneratorKind::PositionGradient | GeneratorKind::DrippingRust) {
                        changed |= prop_row_reset(ui, if g.kind == GeneratorKind::DrippingRust { tr("Up axis") } else { tr("Axis") }, &mut g.axis, dg.axis, |ui, v| {
                            let mut r = ui.selectable_value(v, subcraft_doc::GradientAxis::ALL[0], subcraft_doc::GradientAxis::ALL[0].label());
                            for axis in &subcraft_doc::GradientAxis::ALL[1..] {
                                r |= ui.selectable_value(v, *axis, axis.label());
                            }
                            r
                        }).changed();
                    }
                    if g.kind.is_edge_wear() {
                        let mut natural = g.edge_spread.is_some();
                        let r = ui.checkbox(&mut natural, tr("Natural edge wear")).on_hover_text(tr("Surface-constrained spread with an irregular boundary. Older projects retain their original wear until enabled."));
                        if crate::widgets::reset_on(ui, r, &mut natural, dg.edge_spread.is_some()).changed() {
                            g.edge_spread = natural.then(subcraft_doc::EdgeSpread::default); changed = true;
                        }
                        // Spread is always offered (wear made without natural wear, such as the
                        // built-in smart materials' chip lines, used to hide it): moving it turns
                        // natural edge wear on with that reach.
                        let mut distance = g.edge_spread.map_or(subcraft_doc::EdgeSpread::default().distance, |s| s.distance);
                        let natural_on = g.edge_spread.is_some();
                        let d_distance = dg.edge_spread.map_or(subcraft_doc::EdgeSpread::default().distance, |s| s.distance);
                        if slider_row_reset(ui, tr("Spread"), &mut distance, d_distance, |v| egui::Slider::new(v, 0.0..=12.5).suffix("%"))
                            .on_hover_text(if natural_on { "How far wear can reach from an exposed edge along the surface, as a percentage of the model's longest dimension. Level decides how much of that reach is worn. Follows connected edges, not UV islands." } else { "How far wear can reach from an exposed edge along the surface. Moving it turns on natural edge wear (this wear currently follows the baked curvature only)." })
                            .changed()
                        {
                            g.edge_spread.get_or_insert_with(subcraft_doc::EdgeSpread::default).distance = distance;
                            changed = true;
                        }
                        if let Some(spread) = &mut g.edge_spread {
                            let dspread = dg.edge_spread.unwrap_or_default();
                            changed |= slider_row_reset(ui, tr("Variation"), &mut spread.variation, dspread.variation, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Irregular, chipped boundary, independent of Breakup. Zero gives a clean geometric band.")).changed();
                            if !spread.level_reach {
                                prop_row(ui, "", |ui| {
                                    if ui.checkbox(&mut spread.level_reach, tr("Level controls the amount")).on_hover_text("This wear was made when Level only selected baked detail and Spread alone set the reach. Turn on to make Level the amount of wear within Spread.").changed() { changed = true; }
                                });
                            }
                        }
                    }
                    if g.kind == GeneratorKind::MeshMap(MeshMapKind::Curvature) {
                        changed |= curvature_controls(ui, g);
                    }
                    changed |= map_channel_controls(ui, g);
                    changed |= level_controls(ui, g);
                    let mut size = g.pattern_size();
                    if slider_row_reset(ui, tr("Pattern size"), &mut size, dg.pattern_size(), |v| egui::Slider::new(v, 1.0..=100.0).logarithmic(true).suffix("%")).changed() {
                        g.set_pattern_size(size); changed = true;
                    }
                    changed |= painter_controls(ui, g);
                    changed |= fiber_controls(ui, g);
    changed |= drip_controls(ui, g);
                    if custom_grunge_row(ui, state, g, &mut changed) {
                        crate::files::pick(ui.ctx(), crate::files::Purpose::GeneratorGrunge { layer, effect: e.id }, crate::files::IMAGES, false, None);
                    }
                    changed |= prop_row_reset(ui, tr("Seed"), &mut g.noise.seed, dg.noise.seed, |ui, seed| {
                        let mut r = ui.add(egui::DragValue::new(seed).speed(1.));
                        if ui.small_button(tr("Next")).on_hover_text(tr("Try the next deterministic pattern seed")).clicked() {
                            *seed = seed.wrapping_add(1);
                            r.mark_changed();
                        }
                        if ui.small_button(tr("Random")).on_hover_text(tr("Pick a new random seed")).clicked() {
                            *seed = random_seed();
                            r.mark_changed();
                        }
                        r
                    }).changed();
                    for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                        let mut percent = g.offset[axis] * 100.0;
                        if slider_row_reset(ui, &format!("Offset {name}"), &mut percent, dg.offset[axis] * 100.0, |v| egui::Slider::new(v, -100.0..=100.0).suffix("%").max_decimals(1))
                            .on_hover_text("Slides the breakup pattern through the model along this axis, as a percentage of the model's longest dimension. The seed and pattern size stay the same.").changed() {
                            g.offset[axis] = percent / 100.0; changed = true;
                        }
                    }
                    if !g.kind.is_edge_wear() || g.edge_spread.is_none() {
                        let r = ui.checkbox(&mut g.organic_breakup, tr("Reduce repetition"));
                        changed |= crate::widgets::reset_on(ui, r, &mut g.organic_breakup, dg.organic_breakup).changed();
                    }
                    changed |= check_row_reset(ui, "", tr("Invert"), &mut g.invert, dg.invert).changed();
                    if g.kind == GeneratorKind::Directional {
                        // Painter's Light: the direction as two angles, plus attenuation.
                        let (mut h, mut v) = subcraft_doc::light_angles(g.direction);
                        let (dh, dv) = subcraft_doc::light_angles(dg.direction);
                        let a = slider_row_reset(ui, tr("Horizontal Angle"), &mut h, dh, |x| egui::Slider::new(x, -180.0..=180.0).suffix("\u{00b0}")).changed();
                        let b = slider_row_reset(ui, tr("Vertical Angle"), &mut v, dv, |x| egui::Slider::new(x, -90.0..=90.0).suffix("\u{00b0}")).changed();
                        if a || b {
                            g.direction = subcraft_doc::light_direction(h, v);
                            changed = true;
                        }
                        changed |= prop_row_reset(ui, tr("Direction"), &mut g.direction, dg.direction, |ui, direction| {
                            let [x, y, z] = direction;
                            ui.add(egui::DragValue::new(x).range(-1.0..=1.0).speed(0.01))
                                | ui.add(egui::DragValue::new(y).range(-1.0..=1.0).speed(0.01))
                                | ui.add(egui::DragValue::new(z).range(-1.0..=1.0).speed(0.01))
                        }).changed();
                        let mut att = g.shape.map_or(0.0, |s| s.attenuation);
                        if slider_row_reset(ui, tr("Light Attenuation"), &mut att, dg.shape.map_or(0.0, |s| s.attenuation), |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Fades the light toward the side of the model facing away from it")).changed() {
                            g.shape = Some(subcraft_doc::ShapeSettings { attenuation: att, ..g.shape_settings() });
                            changed = true;
                        }
                    }
                    // Micro details: the Normal / Height below add curvature and occlusion (Painter's
                    // Use Micro Details). One Amount slider; Painter's own controls fold out below it.
                    if g.accepts_micro_details() {
                        let mut details_on = g.micro_details.is_some_and(|d| d.enabled);
                        prop_row(ui, "", |ui| {
                            if ui.checkbox(&mut details_on, tr("Micro details (from Normal / Height below)")).on_hover_text(tr("Also reads the normal and height maps of the layers below, so wear catches their small raised details and dirt settles into their small grooves, as Painter's Use Micro Details does. Needs a layer below with a Normal or Height map.")).changed() {
                                g.set_micro_details_enabled(details_on); changed = true;
                            }
                        });
                        if let Some(d) = g.micro_details.as_mut().filter(|d| d.enabled) {
                            let dd = subcraft_doc::MicroDetails::default();
                            changed |= slider_row_reset(ui, tr("Micro details amount"), &mut d.amount, dd.amount, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("How much the fine relief below adds to the baked curvature and occlusion")).changed();
                            egui::CollapsingHeader::new(tr("Micro details settings")).id_salt("micro_details_settings").show(ui, |ui| {
                                changed |= check_row_reset(ui, "", tr("Micro Normal"), &mut d.micro_normal, dd.micro_normal).changed();
                                changed |= check_row_reset(ui, "", tr("Micro Height"), &mut d.micro_height, dd.micro_height).changed();
                                changed |= prop_row_reset(ui, tr("Curvature Type"), &mut d.curvature_type, dd.curvature_type, |ui, v| {
                                    let all = subcraft_doc::MicroCurvatureType::ALL;
                                    let mut r = ui.selectable_value(v, all[0], tr(all[0].label()));
                                    for t in &all[1..] {
                                        r |= ui.selectable_value(v, *t, tr(t.label()));
                                    }
                                    r
                                }).changed();
                                changed |= slider_row_reset(ui, tr("Curvature Intensity"), &mut d.curvature_intensity, dd.curvature_intensity, |v| egui::Slider::new(v, 0.0..=4.0)).changed();
                                changed |= slider_row_reset(ui, tr("Height Details Intensity"), &mut d.height_intensity, dd.height_intensity, |v| egui::Slider::new(v, 0.0..=4.0)).changed();
                                changed |= slider_row_reset(ui, tr("AO Radius"), &mut d.ao_radius, dd.ao_radius, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                                changed |= slider_row_reset(ui, tr("AO Depth"), &mut d.ao_depth, dd.ao_depth, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                            });
                        }
                    }
                    // Micro effect: the same mask also writes Normal / Height of the layers below.
                    let mut micro_on = g.micro.is_some_and(|m| m.enabled);
                    prop_row(ui, "", |ui| {
                        if ui.checkbox(&mut micro_on, tr("Micro effect (Normal / Height)")).on_hover_text(tr("Also applies this generator's pattern, grain included, to the Normal and Height of the layers below it: wear chips the surface, dirt fills it. Only channels that already hold a normal or height map change; none is created. Costs extra only while on.")).changed() {
                            g.set_micro_enabled(micro_on); changed = true;
                        }
                    });
                    if let Some(m) = g.micro.as_mut().filter(|m| m.enabled) {
                        let dm = subcraft_doc::MicroEffect::default();
                        changed |= slider_row_reset(ui, tr("Micro amount"), &mut m.amount, dm.amount, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Height change at full mask. Normals follow the height slope.")).changed();
                        changed |= prop_row_reset(ui, tr("Micro direction"), &mut m.direction, dm.direction, |ui, v| {
                            ui.selectable_value(v, subcraft_doc::MicroDirection::Raise, tr("Raise")) | ui.selectable_value(v, subcraft_doc::MicroDirection::Carve, tr("Carve"))
                        }).changed();
                        changed |= check_row_reset(ui, "", tr("Grain follows generator"), &mut m.grain_follows, dm.grain_follows).on_hover_text(tr("Pit the micro surface with the generator's fine grain, so it is as speckled as the mask. Off: a smooth surface that follows the mask only.")).changed();
                    }
                }
                MaskEffectKind::Fill { value, procedural, projection } => {
                    let mut use_procedural = procedural.is_some();
                    if ui.checkbox(&mut use_procedural, tr("Procedural")).changed() {
                        *procedural = use_procedural.then(|| ProceduralParams::new(ProceduralKind::Clouds));
                        changed = true;
                    }
                    if let Some(p) = procedural {
                        let dp = ProceduralParams::new(p.kind);
                        changed |= prop_row_reset(ui, tr("Pattern"), &mut p.kind, ProceduralKind::Clouds, |ui, v| egui::ComboBox::from_id_salt("mask_pattern").selected_text(v.label()).show_ui(ui, |ui| {
                            for kind in ProceduralKind::ALL { ui.selectable_value(v, kind, kind.label()); }
                        }).response).changed();
                        changed |= slider_row_reset(ui, tr("Scale"), &mut p.scale, dp.scale, |v| egui::Slider::new(v, 1.0..=64.0)).changed();
                        changed |= slider_row_reset(ui, tr("Balance"), &mut p.balance, dp.balance, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                        changed |= slider_row_reset(ui, tr("Contrast"), &mut p.contrast, dp.contrast, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                        changed |= prop_row_reset(ui, tr("Seed"), &mut p.seed, dp.seed, |ui, v| ui.add(egui::DragValue::new(v))).changed();
                        let r = ui.checkbox(&mut p.invert, tr("Invert pattern"));
                        changed |= crate::widgets::reset_on(ui, r, &mut p.invert, dp.invert).changed();
                        changed |= scratch_controls(ui, p, ("mask_scratch", 0));
                    } else { changed |= slider_row_reset(ui, tr("Value"), value, 1.0, |v| egui::Slider::new(v, 0.0..=1.0)).changed(); }
                    changed |= projection_editor(ui, projection);
                    changed |= projection_options(ui, projection);
                }
                MaskEffectKind::Levels(l) => {
                    let key = subcraft_app::layer_previews::PreviewKey { layer, channel: ChannelKind::Roughness, mask: true, effect: Some(e.id), size: 0 };
                    changed |= levels_editor(ui, state, key, l, false);
                }
                MaskEffectKind::Compare(c) => {
                    let channels: Vec<ChannelKind> = state.session.selected_texture_set().channel_kinds().collect();
                    changed |= compare_editor(ui, c, &channels);
                }
                MaskEffectKind::Filter(filter) => {
                    changed |= super::filter::editor(ui, filter, None);
                    if let Some(slot) = filter_image_row(ui, state, filter, |_| subcraft_doc::RefSite::Mask { layer, effect: e.id }, ChannelKind::Height, &mut changed) {
                        crate::files::pick(ui.ctx(), crate::files::Purpose::FilterImage { layer, effect: e.id, mask: true, slot }, crate::files::IMAGES, false, None);
                    }
                    hint(ui, tr("Filters the mask below this effect; opacity mixes the result with that input."));
                }
                MaskEffectKind::Image { resource, projection, invert, balance, contrast } => {
                    // A Substance generator: its graph renders the image in UV space.
                    if let Some(graph) = e.graph.clone() {
                        let now = ui.input(|i| i.time);
                        super::graph_params::generator_section(state, ui, layer, e.id, &graph, now);
                    } else if image_row(ui, state, *resource) {
                        crate::files::pick(ui.ctx(), crate::files::Purpose::MaskImage { layer, effect: e.id }, crate::files::IMAGES, false, None);
                    }
                    changed |= slider_row_reset(ui, tr("Balance"), balance, 0.5, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                    changed |= slider_row_reset(ui, tr("Contrast"), contrast, 0.0, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                    changed |= check_row_reset(ui, "", tr("Invert"), invert, false).changed();
                    if e.graph.is_none() {
                        changed |= projection_editor(ui, projection);
                        changed |= projection_options(ui, projection);
                        hint(ui, tr("Uses the image's transparency if it has any, otherwise its brightness."));
                    }
                }
                MaskEffectKind::IdColor(id) => changed |= id_color_editor(ui, state, layer, e.id, id, cmds),
                _ => {}
            }
        }
    });
    ui.add_space(4.0);
    if changed {
        if default_name { eff.name = eff.kind.label(); }
        cmds.push(Command::SetMaskEffect { layer, effect: eff });
    }
}

/// ID Color Mask (ADR-0041): picked swatches with remove buttons, a 3D-view eyedropper,
/// tolerance/softness/invert. Swatch edits are their own undo steps (`SetIdColors`).
fn id_color_editor(ui: &mut Ui, state: &mut UiState, layer: subcraft_core::LayerId, effect: subcraft_core::EffectId, id: &mut subcraft_doc::IdColorMask, cmds: &mut Vec<Command>) -> bool {
    let mut changed = false;
    let texture_set = state.session.selection().texture_set;
    // Issue #733: which ID map to compare, once the set has additional ones.
    let extra: Vec<subcraft_core::MeshMapKind> = subcraft_core::MeshMapKind::EXTRA_IDS.into_iter()
        .filter(|k| *k == id.map || state.session.mesh_maps(texture_set).is_some_and(|m| m.get(*k).is_some()))
        .collect();
    if !extra.is_empty() {
        let before = id.map;
        prop_row(ui, tr("ID map"), |ui| {
            egui::ComboBox::from_id_salt(("id_color_map", effect)).selected_text(tr(id.map.display_name())).show_ui(ui, |ui| {
                for k in std::iter::once(subcraft_core::MeshMapKind::Id).chain(extra.iter().copied()) {
                    ui.selectable_value(&mut id.map, k, tr(k.display_name()));
                }
            }).response
        }).on_hover_text(tr("The baked ID map whose colors this mask selects"));
        changed |= id.map != before;
    }
    let has_map = state.session.mesh_maps(texture_set).is_some_and(|m| m.get(id.map).is_some());
    if !has_map {
        hint(ui, tr("No ID map baked: this mask stays black. Bake an ID map in Bake Mesh Maps."));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (i, c) in id.colors.iter().enumerate() {
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let fill = egui::Color32::from_rgb(byte(c[0]), byte(c[1]), byte(c[2]));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 3.0, fill);
            if icon_button(ui, icons::X, "Remove this ID color").clicked() {
                let mut colors = id.colors.clone();
                colors.remove(i);
                cmds.push(Command::SetIdColors { layer, effect, colors });
            }
        }
        if id.colors.is_empty() { ui.label(RichText::new(tr("No colors picked")).font(theme::font(12.0)).color(TEXT_FAINT())); }
    });
    let active = state.picking_id_color == Some((layer, effect));
    let label = if active { "Picking: click to add, Alt+click to remove (Esc to stop)" } else { "Pick from model" };
    if ui.add(egui::Button::new(RichText::new(format!("{}  {label}", icons::CROSSHAIR)).font(theme::font(12.0))).selected(active))
        .on_hover_text(tr("Click parts in the 3D view to add their ID color"))
        .clicked()
    {
        state.picking_id_color = if active { None } else { Some((layer, effect)) };
        if !active { state.picking_parts = false; }
    }
    let did = subcraft_doc::IdColorMask::default();
    let mut hardness = 1.0 - id.softness;
    if slider_row_reset(ui, tr("Hardness"), &mut hardness, 1.0 - did.softness, |v| egui::Slider::new(v, 0.0..=1.0).max_decimals(3)).on_hover_text(tr("1 cuts hard at the tolerance; lower values fade out beyond it")).changed() {
        id.softness = (1.0 - hardness).clamp(0.0, 1.0);
        changed = true;
    }
    changed |= slider_row_reset(ui, tr("Tolerance"), &mut id.tolerance, did.tolerance, |v| egui::Slider::new(v, 0.0..=1.0).max_decimals(3)).on_hover_text(tr("Largest RGB distance from a picked color that still counts as a full match")).changed();
    changed |= slider_row_reset(ui, tr("Output value"), &mut id.output, did.output, |v| egui::Slider::new(v, 0.0..=1.0)).on_hover_text(tr("Gray written where the colors match")).changed();
    let background = id.background;
    prop_row_reset(ui, tr("Background color"), &mut id.background, did.background, |ui, v| {
        egui::ComboBox::from_id_salt("selection_background").selected_text(tr(v.label())).show_ui(ui, |ui| {
            for b in subcraft_doc::SelectionBackground::ALL {
                ui.selectable_value(v, b, tr(b.label()));
            }
        }).response
    });
    changed |= id.background != background;
    // Older projects' invert switch: shown only while it is on, so it can be turned off.
    if id.invert {
        changed |= check_row_reset(ui, "", tr("Invert"), &mut id.invert, did.invert).changed();
    }
    changed
}

/// Painter's Levels: the component dropdown (colour channels), the input histogram, the five
/// handles of the shown component, then Auto, Invert and Clamp. `key` names the effect whose
/// input the histogram shows.
pub(crate) fn levels_editor(ui: &mut Ui, state: &mut UiState, key: subcraft_app::layer_previews::PreviewKey, levels: &mut Levels, color: bool) -> bool {
    let mut changed = false;
    let id = egui::Id::new(("levels_component", key.effect));
    let mut component: Option<usize> = if color { ui.ctx().data(|d| d.get_temp(id)).unwrap_or(None) } else { None };
    if color {
        const NAMES: [&str; 4] = ["RGB", "R", "G", "B"];
        let at = component.map_or(0, |c| c + 1);
        prop_row(ui, tr("Component"), |ui| {
            egui::ComboBox::from_id_salt(id).selected_text(NAMES[at]).show_ui(ui, |ui| {
                for (i, name) in NAMES.iter().enumerate() {
                    if ui.selectable_label(i == at, *name).clicked() {
                        component = i.checked_sub(1);
                    }
                }
            });
        });
        ui.ctx().data_mut(|d| d.insert_temp(id, component));
    }
    let histogram = state.layer_previews.histogram(&state.session, key);
    // R, G, B or the luminance (RGB, and gray inputs).
    let shown = component.unwrap_or(3);
    let mut r = levels.component(component);
    let before = r;
    // Painter's handles: low, midtone and high on the input histogram, low and high on the
    // output ramp, dragged directly.
    let bins: &[u32] = histogram.as_ref().map_or(&[], |h| &h.bins[shown][..]);
    histogram_strip(ui, egui::Id::new(("levels_in", key.effect)), bins, &mut r);
    output_strip(ui, egui::Id::new(("levels_out", key.effect)), &mut r);
    let dr = subcraft_doc::LevelsRange::default();
    slider_row_reset(ui, tr("In low"), &mut r.in_low, dr.in_low, |v| egui::Slider::new(v, 0.0..=1.0));
    slider_row_reset(ui, tr("Gamma"), &mut r.gamma, dr.gamma, |v| egui::Slider::new(v, subcraft_doc::LEVELS_GAMMA_MIN..=subcraft_doc::LEVELS_GAMMA_MAX).logarithmic(true));
    slider_row_reset(ui, tr("In high"), &mut r.in_high, dr.in_high, |v| egui::Slider::new(v, 0.0..=1.0));
    slider_row_reset(ui, tr("Out low"), &mut r.out_low, dr.out_low, |v| egui::Slider::new(v, 0.0..=1.0));
    slider_row_reset(ui, tr("Out high"), &mut r.out_high, dr.out_high, |v| egui::Slider::new(v, 0.0..=1.0));
    if r != before {
        levels.set_component(component, r);
        changed = true;
    }
    prop_row(ui, "", |ui| {
        let auto = ui.add_enabled(histogram.as_ref().is_some_and(|h| h.count > 0), egui::Button::new(tr("Auto")))
            .on_hover_text(tr("Input handles at the darkest and brightest input values"));
        if auto.clicked() && let Some(h) = &histogram {
            levels.auto(component, h.min[shown], h.max[shown]);
            changed = true;
        }
        if ui.button(tr("Invert")).on_hover_text(tr("Swap the output handles")).clicked() {
            levels.invert(component);
            changed = true;
        }
        let r = ui.checkbox(&mut levels.clamp, tr("Clamp")).on_hover_text(tr("Keep values between the input handles; off, they extend past them (HDR)"));
        changed |= crate::widgets::reset_on(ui, r, &mut levels.clamp, Levels::default().clamp).changed();
    });
    changed
}

/// Height of the handle row under a Levels strip.
const LEVELS_HANDLE_ROW: f32 = 9.0;

/// Drag the Levels handles of one strip: a press grabs the closest of `handles` (8 px), the
/// drag moves it. Returns whether `r` changed.
fn levels_handle_drag(ui: &Ui, id: egui::Id, resp: &egui::Response, strip: egui::Rect, handles: &[subcraft_doc::LevelsHandle], r: &mut subcraft_doc::LevelsRange) -> bool {
    use subcraft_doc::LevelsHandle;
    let to_v = |x: f32| ((x - strip.left()) / strip.width().max(1.0)).clamp(0.0, 1.0);
    let tolerance = 8.0 / strip.width().max(1.0);
    if resp.hovered() && let Some(p) = resp.hover_pos() && r.grab(handles, to_v(p.x), tolerance).is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if resp.drag_started() {
        let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
        let grabbed = origin.and_then(|p| r.grab(handles, to_v(p.x), tolerance));
        ui.ctx().data_mut(|d| d.insert_temp(id, grabbed));
    }
    let mut changed = false;
    if resp.dragged()
        && let Some(Some(h)) = ui.ctx().data(|d| d.get_temp::<Option<LevelsHandle>>(id))
        && let Some(p) = resp.interact_pointer_pos()
    {
        let before = *r;
        r.drag(h, to_v(p.x));
        changed = *r != before;
    }
    if resp.drag_stopped() {
        ui.ctx().data_mut(|d| d.remove::<Option<LevelsHandle>>(id));
    }
    changed
}

/// A Levels handle: a small triangle pointing up at `x` from the handle row.
fn levels_handle_shape(x: f32, row_top: f32, fill: egui::Color32) -> egui::Shape {
    let h = LEVELS_HANDLE_ROW - 1.0;
    egui::Shape::convex_polygon(vec![egui::pos2(x, row_top), egui::pos2(x + h * 0.6, row_top + h), egui::pos2(x - h * 0.6, row_top + h)], fill, egui::Stroke::new(1.0, theme::FIELD()))
}

/// Painter's output ramp: black to white, with the output low / high handles to drag.
fn output_strip(ui: &mut Ui, id: egui::Id, r: &mut subcraft_doc::LevelsRange) -> bool {
    use subcraft_doc::LevelsHandle;
    let width = ui.available_width().min(320.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 10.0 + LEVELS_HANDLE_ROW), egui::Sense::drag());
    let strip = egui::Rect::from_min_size(rect.min, egui::vec2(width, 10.0));
    let changed = levels_handle_drag(ui, id, &resp, strip, &LevelsHandle::OUTPUT, r);
    let painter = ui.painter_at(rect.expand(4.0));
    const STEPS: usize = 32;
    let step = strip.width() / STEPS as f32;
    for i in 0..STEPS {
        let g = (i as f32 / (STEPS - 1) as f32 * 255.0).round() as u8;
        let x = strip.left() + i as f32 * step;
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x, strip.top()), egui::pos2(x + step + 0.5, strip.bottom())), 0.0, egui::Color32::from_gray(g));
    }
    for (h, color) in [(LevelsHandle::OutLow, theme::TEXT()), (LevelsHandle::OutHigh, theme::TEXT())] {
        painter.add(levels_handle_shape(strip.left() + r.handle(h).clamp(0.0, 1.0) * strip.width(), strip.bottom() + 1.0, color));
    }
    resp.on_hover_text(tr("Output low and high: drag the handles"));
    changed
}

/// A histogram as bars, with the input low / midtone / high handles to drag (Painter): the
/// midtone sets the gamma and follows the other two.
fn histogram_strip(ui: &mut Ui, id: egui::Id, bins: &[u32], r: &mut subcraft_doc::LevelsRange) -> bool {
    use subcraft_doc::LevelsHandle;
    let width = ui.available_width().min(320.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 48.0 + LEVELS_HANDLE_ROW), egui::Sense::drag());
    let handle_rect = rect;
    let rect = egui::Rect::from_min_size(rect.min, egui::vec2(width, 48.0));
    let changed = levels_handle_drag(ui, id, &resp, rect, &LevelsHandle::INPUT, r);
    let r = *r;
    let handles = ui.painter_at(handle_rect.expand(4.0));
    for (h, color) in [(LevelsHandle::InLow, theme::TEXT()), (LevelsHandle::Midtone, theme::ACCENT()), (LevelsHandle::InHigh, theme::TEXT())] {
        handles.add(levels_handle_shape(rect.left() + r.handle(h).clamp(0.0, 1.0) * rect.width(), rect.bottom() + 1.0, color));
    }
    resp.on_hover_text(tr("Input low, midtone and high: drag the handles"));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::FIELD());
    // Scale by the second-largest bin so one huge spike (a flat area) does not flatten the rest.
    let mut sorted: Vec<u32> = bins.to_vec();
    sorted.sort_unstable();
    let top = sorted.iter().rev().nth(1).copied().unwrap_or(0).max(1) as f32;
    let step = rect.width() / bins.len().max(1) as f32;
    for (i, &b) in bins.iter().enumerate() {
        let h = (b as f32 / top).min(1.0) * rect.height();
        let x = rect.left() + i as f32 * step;
        painter.rect_filled(egui::Rect::from_min_max(egui::pos2(x, rect.bottom() - h), egui::pos2(x + step.max(1.0), rect.bottom())), 0.0, theme::TEXT_FAINT());
    }
    let mark = |v: f32, color: egui::Color32| {
        let x = rect.left() + v.clamp(0.0, 1.0) * rect.width();
        painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(1.0, color));
    };
    mark(r.in_low, theme::TEXT());
    mark(r.in_high, theme::TEXT());
    // The input value that maps to the output midpoint.
    mark(r.midtone(), theme::ACCENT());
    changed
}

/// Painter's Compare Mask: channel, the left operand / operation / right operand row, then
/// Constant, Tolerance and Hardness.
fn compare_editor(ui: &mut Ui, c: &mut subcraft_doc::CompareMask, channels: &[ChannelKind]) -> bool {
    use subcraft_doc::{CompareOp, CompareOperand};
    let mut changed = false;
    let dc = subcraft_doc::CompareMask::default();
    prop_row(ui, tr("Channel"), |ui| {
        egui::ComboBox::from_id_salt("compare_channel").selected_text(c.channel.display_name()).show_ui(ui, |ui| {
            for k in channels {
                changed |= ui.selectable_value(&mut c.channel, *k, k.display_name()).changed();
            }
        });
    });
    let operand = |ui: &mut Ui, id: &str, o: &mut CompareOperand| -> bool {
        let mut changed = false;
        egui::ComboBox::from_id_salt(id).width(96.0).selected_text(tr(o.label())).show_ui(ui, |ui| {
            for v in CompareOperand::ALL {
                changed |= ui.selectable_value(o, v, tr(v.label())).changed();
            }
        });
        changed
    };
    // The whole comparison (left operand, operation, right operand) resets together.
    let before = (c.left, c.op, c.right);
    let mut cmp = before;
    prop_row_reset(ui, tr("Compare"), &mut cmp, (dc.left, dc.op, dc.right), |ui, (left, op, right)| {
        ui.scope(|ui| {
            operand(ui, "compare_left", left);
            egui::ComboBox::from_id_salt("compare_op").width(110.0).selected_text(tr(op.label())).show_ui(ui, |ui| {
                for v in CompareOp::ALL {
                    ui.selectable_value(op, v, tr(v.label()));
                }
            });
            operand(ui, "compare_right", right);
        })
        .response
    });
    if cmp != before {
        (c.left, c.op, c.right) = cmp;
        changed = true;
    }
    let uses_constant = c.left == CompareOperand::Constant || c.right == CompareOperand::Constant;
    ui.add_enabled_ui(uses_constant, |ui| changed |= slider_row_reset(ui, tr("Constant"), &mut c.constant, dc.constant, |v| egui::Slider::new(v, 0.0..=1.0)).changed());
    ui.add_enabled_ui(c.op == CompareOp::Within, |ui| changed |= slider_row_reset(ui, tr("Tolerance"), &mut c.tolerance, dc.tolerance, |v| egui::Slider::new(v, 0.0..=1.0)).changed());
    changed |= slider_row_reset(ui, tr("Hardness"), &mut c.hardness, dc.hardness, |v| egui::Slider::new(v, 0.0..=1.0))
        .on_hover_text(tr("1 cuts hard where the comparison flips; lower values blend across it"))
        .changed();
    hint(ui, tr("White where the comparison holds. Layers Below is the channel as composited under this layer; This Layer is this layer's own content."));
    changed
}

/// Controls of the scratch generator (shown only for that pattern): presets, then one slider
/// per setting with ranges that stay sensible. True if anything changed.
fn scratch_controls(ui: &mut Ui, params: &mut ProceduralParams, id: (&str, u32)) -> bool {
    if params.kind != ProceduralKind::Scratch {
        return false;
    }
    let mut changed = false;
    prop_row(ui, tr("Preset"), |ui| {
        egui::ComboBox::from_id_salt(id).selected_text("Choose…").show_ui(ui, |ui| {
            for preset in subcraft_doc::ScratchPreset::ALL {
                if ui.selectable_label(false, preset.label()).clicked() {
                    preset.apply(params);
                    changed = true;
                }
            }
        });
    });
    let s = &mut params.scratch;
    let ds = subcraft_doc::ScratchParams::default();
    changed |= slider_row_reset(ui, tr("Direction"), &mut s.angle_deg, ds.angle_deg, |v| egui::Slider::new(v, 0.0..=180.0).suffix("°")).changed();
    changed |= slider_row_reset(ui, tr("Spread"), &mut s.spread_deg, ds.spread_deg, |v| egui::Slider::new(v, 0.0..=90.0).suffix("°")).changed();
    changed |= slider_row_reset(ui, tr("Length"), &mut s.length, ds.length, |v| egui::Slider::new(v, 0.1..=2.0)).changed();
    changed |= slider_row_reset(ui, tr("Length var."), &mut s.length_var, ds.length_var, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Width"), &mut s.width, ds.width, |v| egui::Slider::new(v, 0.001..=0.06).logarithmic(true)).changed();
    changed |= slider_row_reset(ui, tr("Width var."), &mut s.width_var, ds.width_var, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Density"), &mut s.density, ds.density, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Curvature"), &mut s.curvature, ds.curvature, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Depth falloff"), &mut s.depth_falloff, ds.depth_falloff, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Clustering"), &mut s.cluster, ds.cluster, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    changed |= slider_row_reset(ui, tr("Edge wear"), &mut s.wear, ds.wear, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
    hint(ui, tr("Edge wear keeps scratches near edges and grooves; it needs baked mesh maps (Ctrl+B)."));
    changed
}

/// Thumbnail, name and size of an image resource, with a Replace button. True if clicked.
/// Value controls of an enabled fill channel (source parameters, then strength). Returns
/// (changed, image picker requested). Shared by fill layers and Fill content effects.
pub(crate) fn source_controls(ui: &mut Ui, state: &mut UiState, kind: ChannelKind, ch: &mut FillChannel) -> (bool, bool) {
    let mut changed = false;
    let mut pick_image = false;
    let kind = &kind;
    if ch.enabled {
        ui.add_space(2.0);
        match &mut ch.source {
            FillSource::Uniform { value } => {
                changed |= prop_row_reset(ui, tr("Value"), value, default_uniform(*kind), |ui, v| crate::widgets::edit_response(ui, |ui| channel_value(ui, *kind, v))).changed();
            }
            FillSource::Procedural { params, low, high } => {
                let dp = ProceduralParams::new(params.kind);
                let pattern = params.kind;
                prop_row_reset(ui, tr("Pattern"), &mut params.kind, ProceduralKind::Clouds, |ui, v| {
                    egui::ComboBox::from_id_salt(("kind", *kind)).selected_text(v.label()).show_ui(ui, |ui| {
                        for k in ProceduralKind::ALL {
                            ui.selectable_value(v, k, k.label());
                        }
                    }).response
                });
                changed |= params.kind != pattern;
                changed |= slider_row_reset(ui, tr("Scale"), &mut params.scale, dp.scale, |v| egui::Slider::new(v, 1.0..=64.0).step_by(1.0)).changed();
                changed |= slider_row_reset(ui, tr("Balance"), &mut params.balance, dp.balance, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                changed |= slider_row_reset(ui, tr("Contrast"), &mut params.contrast, dp.contrast, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                changed |= prop_row_reset(ui, tr("Seed"), &mut params.seed, dp.seed, |ui, v| ui.add(egui::DragValue::new(v))).changed();
                changed |= scratch_controls(ui, params, ("fill_scratch", *kind as u32));
                prop_row(ui, tr("Low"), |ui| changed |= channel_value(ui, *kind, low).changed);
                prop_row(ui, tr("High"), |ui| changed |= channel_value(ui, *kind, high).changed);
                changed |= check_row_reset(ui, "", tr("Invert"), &mut params.invert, ProceduralParams::new(params.kind).invert).changed();
            }
            FillSource::MeshMap { map } => {
                prop_row(ui, tr("Map"), |ui| {
                    egui::ComboBox::from_id_salt(("map", *kind)).selected_text(map.display_name()).show_ui(ui, |ui| {
                        // The additional ID maps (issue #733) once one is set up or chosen.
                        let (current, baked) = (*map, state.session.extra_id_maps(state.session.selection().texture_set));
                        let extra: Vec<MeshMapKind> = MeshMapKind::EXTRA_IDS.into_iter().filter(|k| *k == current || baked.contains(k)).collect();
                        for m in MeshMapKind::ALL.into_iter().chain(extra) {
                            changed |= ui.selectable_value(map, m, m.display_name()).changed();
                        }
                    });
                });
                hint(ui, crate::keys::native("Uses the baked map (Ctrl+B); neutral until baked."));
            }
            // The anchor picker sits above (it needs the layer and the texture set).
            FillSource::Anchor { .. } => {}
            FillSource::Bitmap { resource } => {
                pick_image |= image_row(ui, state, *resource);
                hint(ui, if kind.is_color() {
                    "Color image: read as sRGB. Tiling and rotation are under Projection."
                } else {
                    "Data image: used as-is (no color conversion). Tiling and rotation are under Projection."
                });
                // The same remap a procedural source has. A normal map is left as it is.
                if !matches!(kind, ChannelKind::Normal | ChannelKind::CoatNormal) {
                    let da = subcraft_doc::ImageAdjust::default();
                    changed |= slider_row_reset(ui, tr("Balance"), &mut ch.adjust.balance, da.balance, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                    changed |= slider_row_reset(ui, tr("Contrast"), &mut ch.adjust.contrast, da.contrast, |v| egui::Slider::new(v, 0.0..=1.0)).changed();
                    changed |= check_row_reset(ui, "", tr("Invert"), &mut ch.adjust.invert, da.invert).changed();
                }
            }
        }
    }
    if ch.enabled {
        // How strongly this channel's result applies (bump, normal tilt, value).
        let (label, range, tip) = match kind {
            ChannelKind::Height => ("Strength", 0.0..=4.0, "Bump strength (0 = flat)"),
            ChannelKind::Normal => ("Strength", 0.0..=4.0, "Normal map strength (0 = flat)"),
            ChannelKind::BaseColor => ("Brightness", 0.0..=2.0, "Multiplies the color"),
            ChannelKind::Emissive => ("Intensity", 0.0..=10.0, "Glow intensity"),
            _ => ("Strength", 0.0..=2.0, "Multiplies the value"),
        };
        let r = slider_row_reset(ui, label, &mut ch.strength, FillChannel::default_for(*kind).strength, |v| egui::Slider::new(v, range).max_decimals(2));
        changed |= r.on_hover_text(tip).changed();
    }
    (changed, pick_image)
}

/// The value a fill layer's channel `kind` starts with (see [`FillChannel::default_for`]).
fn default_uniform(kind: ChannelKind) -> subcraft_core::ChannelValue {
    match FillChannel::default_for(kind).source {
        FillSource::Uniform { value } => value,
        _ => kind.default_paint_value(),
    }
}

/// What a click on the channel chips asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelAction {
    /// Toggle a channel the texture set already has (`true`: Alt-click, solo).
    Toggle(ChannelKind, bool),
    /// Add a channel the texture set does not have yet, and turn it on for this layer.
    Add(ChannelKind),
}

/// Channels a fill layer can gain even though the default texture set lacks them.
pub(crate) const ADDABLE_CHANNELS: [ChannelKind; 2] = [ChannelKind::Emissive, ChannelKind::AmbientOcclusion];

/// UI events only: the app owns independent/solo state changes and their undo transaction.
pub(crate) fn channel_toggles(ui: &mut Ui, channels: &[(ChannelKind, bool)]) -> Option<(ChannelKind, bool)> {
    match channel_chips(ui, channels, &[]) {
        Some(ChannelAction::Toggle(kind, solo)) => Some((kind, solo)),
        _ => None,
    }
}

/// Chips for the set's channels plus "+ name" chips for `addable` channels it lacks.
pub(crate) fn channel_chips(ui: &mut Ui, channels: &[(ChannelKind, bool)], addable: &[ChannelKind]) -> Option<ChannelAction> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4., 6.);
        for &(kind, on) in channels {
            let response = crate::widgets::chip(ui, kind.short_name(), on).on_hover_text(format!("{} · Click: toggle · Alt+click: only this channel", kind.display_name()));
            response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, kind.display_name()));
            if response.clicked() { clicked = Some(ChannelAction::Toggle(kind, ui.input(|i| i.modifiers.alt))); }
        }
        for &kind in addable {
            let label = format!("+ {}", kind.short_name());
            let response = crate::widgets::chip(ui, &label, false).on_hover_text(format!("Add the {} channel to this texture set and turn it on for this layer (one undo step)", kind.display_name()));
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.clone()));
            if response.clicked() { clicked = Some(ChannelAction::Add(kind)); }
        }
    });
    clicked
}

/// A fill channel's map slot, as in other painters: the channel's image as a small thumbnail, or a
/// dashed "+" box when it has none. Click to choose an image; Shelf textures and files from the
/// system file browser can be dropped on the channel's row.
fn map_slot(ui: &mut Ui, state: &mut UiState, resource: Option<subcraft_core::ResourceId>, kind: ChannelKind) -> egui::Response {
    let side = 30.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let thumb = resource.and_then(|id| {
        let r = state.session.resources().get(id).cloned()?;
        Some(state.image_thumbs.entry(id).or_insert_with(|| {
            let (w, h, rgba) = r.bitmap.preview_rgba8(96);
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            ui.ctx().load_texture(format!("image-{}", id.0), img, egui::TextureOptions::LINEAR)
        }).clone())
    });
    let hovered = response.hovered();
    match thumb {
        Some(tex) => {
            painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, if hovered { ACCENT() } else { theme::BORDER_STRONG() }), egui::StrokeKind::Inside);
        }
        None => {
            let color = if hovered { ACCENT() } else { TEXT_DIM() };
            let r = rect.shrink(1.0);
            // Dashed outline: four dashes per side.
            for (a, b) in [(r.left_top(), r.right_top()), (r.right_top(), r.right_bottom()), (r.right_bottom(), r.left_bottom()), (r.left_bottom(), r.left_top())] {
                for k in 0..4 {
                    let t0 = k as f32 / 4.0 + 0.04;
                    let t1 = t0 + 0.14;
                    painter.line_segment([a.lerp(b, t0), a.lerp(b, t1)], egui::Stroke::new(1.0, color));
                }
            }
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, "+", theme::font_strong(16.0), color);
        }
    }
    let tip = if resource.is_some() { format!("{} image · Click to replace, or drop a texture on this row", kind.display_name()) }
        else { format!("No {} image · Click to choose one, or drop a texture (from the Shelf or your files) on this row", kind.display_name()) };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{} map", kind.display_name())));
    response.on_hover_text(tip)
}

pub(crate) fn image_row(ui: &mut Ui, state: &mut UiState, resource: subcraft_core::ResourceId) -> bool {
    let Some(r) = state.session.resources().get(resource).cloned() else {
        ui.label(RichText::new(format!("{}  Image missing from the project", icons::WARNING)).color(theme::WARNING()));
        return secondary_button(ui, tr("Choose image…")).clicked();
    };
    let tex = state
        .image_thumbs
        .entry(resource)
        .or_insert_with(|| {
            let (w, h, rgba) = r.bitmap.preview_rgba8(96);
            let img = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            ui.ctx().load_texture(format!("image-{}", resource.0), img, egui::TextureOptions::LINEAR)
        })
        .clone();
    let mut clicked = false;
    ui.horizontal(|ui| {
        let size = tex.size_vec2();
        let scale = 48.0 / size.x.max(size.y);
        ui.image((tex.id(), size * scale));
        ui.vertical(|ui| {
            ui.label(RichText::new(&r.name).color(theme::TEXT()));
            ui.label(RichText::new(format!("{} × {}", r.bitmap.width, r.bitmap.height)).color(TEXT_DIM()).font(theme::font(11.0)));
            clicked = secondary_button(ui, tr("Replace…")).clicked();
        });
    });
    clicked
}

/// Painter-style block title: bold capitals, no caret.
pub(crate) fn block_header(ui: &mut Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text.to_uppercase()).font(theme::font_strong(12.0)).color(theme::TEXT()));
    ui.add_space(4.0);
}

/// Labelled dropdown row (label column, then the combo filling the row). `options` is
/// (value, label); a disabled row shows the current text and nothing to pick.
/// A dropdown row that resets to `default` (the gestures of [`crate::reset_row`]).
fn dropdown_row<T: PartialEq + Copy>(ui: &mut Ui, id: &str, label: &str, value: &mut T, default: T, options: &[(T, &str)], enabled: bool, why_disabled: &str) -> bool {
    let before = *value;
    prop_row_reset(ui, label, value, default, |ui, value| {
        let current = options.iter().find(|o| o.0 == *value).map_or("", |o| o.1);
        ui.add_enabled_ui(enabled, |ui| {
            let r = egui::ComboBox::from_id_salt(("fill_dd", id)).width(ui.available_width().max(60.0)).selected_text(current).show_ui(ui, |ui| {
                for (v, name) in options {
                    ui.selectable_value(value, *v, *name);
                }
            });
            if !enabled && !why_disabled.is_empty() { r.response.on_disabled_hover_text(why_disabled) } else { r.response }
        }).inner
    });
    *value != before
}

/// The rows Painter shows between the Projection dropdown and the UV transformations group:
/// Filtering (every projection), UV Wrap (UV and planar) and Shape crop (tri-planar and planar).
pub(crate) fn projection_options(ui: &mut Ui, proj: &mut Projection) -> bool {
    use subcraft_doc::{FillFiltering, ShapeCrop, UvWrap};
    let mut changed = false;
    let d = Projection::default();
    changed |= dropdown_row(ui, "filtering", tr("Filtering"), &mut proj.filtering, d.filtering, &FillFiltering::ALL.map(|f| (f, f.label())), true, "");
    if proj.mode != ProjectionMode::Triplanar {
        changed |= dropdown_row(ui, "wrap", tr("UV Wrap"), &mut proj.uv_wrap, d.uv_wrap, &UvWrap::ALL.map(|w| (w, w.label())), true, "");
    }
    if proj.mode != ProjectionMode::Uv {
        changed |= dropdown_row(ui, "crop", tr("Shape crop"), &mut proj.shape_crop, d.shape_crop, &ShapeCrop::ALL.map(|c| (c, c.label())), true, "");
    }
    changed
}

/// Warp projection: grid size (while no point was moved, as in Painter), the split tools and
/// a reset. The points themselves are edited in the 3D view.
pub(crate) fn warp_rows(ui: &mut Ui, proj: &mut Projection) -> bool {
    use subcraft_doc::{MAX_WARP_SIDE, WarpGrid};
    if proj.mode != ProjectionMode::Warp {
        return false;
    }
    let axis = proj.planar_axis.min(2);
    let mut grid = proj.warp_grid();
    let before = grid;
    let max = (MAX_WARP_SIDE - 1) as u8;
    let flat = grid.is_flat(axis);
    prop_row(ui, "Grid", |ui| {
        let (mut cols, mut rows) = (grid.cols(), grid.rows());
        ui.add_enabled_ui(flat, |ui| {
            let c = ui.add(egui::DragValue::new(&mut cols).range(1..=max).prefix("columns ")).on_disabled_hover_text("Fixed once a point was moved or the grid was split; Reset grid to change it");
            let r = ui.add(egui::DragValue::new(&mut rows).range(1..=max).prefix("rows "));
            if c.changed() || r.changed() {
                grid = WarpGrid::planar(axis, cols, rows);
            }
        });
    });
    prop_row(ui, "Split", |ui| {
        let (mid_c, mid_r) = (grid.cols() as usize / 2, grid.rows() as usize / 2);
        if ui.small_button("Crosswise").on_hover_text("A row and a column through the middle cells").clicked() {
            grid.split_column(mid_c);
            grid.split_row(mid_r);
        }
        if ui.small_button("Horizontally").on_hover_text("A row through the middle cells").clicked() {
            grid.split_row(mid_r);
        }
        if ui.small_button("Vertically").on_hover_text("A column through the middle cells").clicked() {
            grid.split_column(mid_c);
        }
    });
    let mut changed = false;
    if grid != before {
        proj.warp = Some(grid);
        changed = true;
    }
    if proj.warp.is_some() && ui.small_button("Reset grid").on_hover_text("Back to the flat grid of the planar projection").clicked() {
        proj.warp = None;
        changed = true;
    }
    ui.label(RichText::new("Drag the grid points in the 3D view · Shift+V: Transform warp / Edit vertices").small().color(TEXT_DIM()));
    changed
}

/// Cylindrical projection: the Angle row (how much of the perimeter one tile covers).
fn wrapped_projection_rows(ui: &mut Ui, proj: &mut Projection) -> bool {
    if proj.mode != ProjectionMode::Cylindrical {
        return false;
    }
    slider_row_reset(ui, tr("Angle"), &mut proj.cylinder_angle, Projection::default().cylinder_angle, |v| egui::Slider::new(v, 1.0..=360.0).suffix("\u{00b0}"))
        .on_hover_text(tr("How much of the perimeter the texture covers once"))
        .changed()
}

/// Painter's "3D projection" group: Offset, Rotation and Scale of the projection box, for the
/// 3D projections that have one (tri-planar, planar, spherical, cylindrical).
fn transform3_group(ui: &mut Ui, proj: &mut Projection) -> bool {
    use subcraft_doc::ProjectionTransform as T;
    if !proj.has_transform3() {
        return false;
    }
    let before = proj.transform3;
    fn row(ui: &mut Ui, label: &str, values: &mut [f32; 3], default: [f32; 3], speed: f64, range: std::ops::RangeInclusive<f32>, suffix: &str, hover: &str) {
        prop_row_reset(ui, label, values, default, |ui, values| {
            let [x, y, z] = values;
            [x, y, z].map(|v| ui.add(egui::DragValue::new(v).speed(speed).range(range.clone()).max_decimals(3).suffix(suffix)).on_hover_text(hover))
                .into_iter().reduce(|a, b| a | b).expect("three fields")
        });
    }
    egui::CollapsingHeader::new(RichText::new(tr("3D projection")).font(theme::font_strong(12.0)).color(theme::TEXT())).id_salt("fill_transform3").default_open(false).show(ui, |ui| {
        let t = &mut proj.transform3;
        let dt = T::default();
        row(ui, tr("Offset"), &mut t.offset, dt.offset, 0.005, -T::MAX_OFFSET..=T::MAX_OFFSET, "", tr("X, Y, Z in units of the model's bounding box; 0 is centred"));
        row(ui, tr("Rotation"), &mut t.rotation_deg, dt.rotation_deg, 0.5, -360.0..=360.0, "\u{00b0}", tr("Degrees about X, Y, Z (applied in that order)"));
        row(ui, tr("Scale"), &mut t.scale, dt.scale, 0.005, T::MIN_SCALE..=T::MAX_SCALE, "", tr("Size of the projection box on X, Y, Z; with Shape crop on, a planar projection reaches as deep as its scale along the projection axis"));
        // Painter's Mirror on X / Y / Z: flips the projected image along the box's axis.
        prop_row_reset(ui, "Mirror", &mut t.mirror, dt.mirror, |ui, mirror| {
            let [x, y, z] = mirror;
            [(x, "X"), (y, "Y"), (z, "Z")].map(|(on, axis)| ui.toggle_value(on, axis).on_hover_text(format!("Mirror the projected image along the box's {axis} axis")))
                .into_iter().reduce(|a, b| a | b).expect("three toggles")
        });
        if ui.add_enabled(!t.is_identity(), egui::Button::new(tr("Reset")).small()).clicked() {
            *t = T::default();
        }
    });
    proj.transform3 != before
}

/// Painter's Backface culling of a planar or cylindrical projection: the toggle, the Angle
/// (planar) and the Hardness.
fn backface_rows(ui: &mut Ui, proj: &mut Projection) -> bool {
    if !matches!(proj.mode, ProjectionMode::Planar | ProjectionMode::Cylindrical) {
        return false;
    }
    let before = proj.backface;
    let depth_before = proj.depth_culling;
    let wrapped = proj.wrap_edges;
    if proj.mode == subcraft_doc::ProjectionMode::Planar {
        check_row_reset(ui, "", "Wrap around edges", &mut proj.wrap_edges, Projection::default().wrap_edges)
            .on_hover_text("The image follows the surface over edges and curves, like a sticker, instead of being projected straight down");
    }
    let mut on = proj.backface.is_some();
    if check_row_reset(ui, "", tr("Backface culling"), &mut on, Projection::default().backface.is_some()).on_hover_text(tr("Project only on the surfaces that face the projection")).changed() {
        proj.backface = on.then(subcraft_doc::BackfaceCulling::default);
    }
    let planar = proj.mode == ProjectionMode::Planar;
    if let Some(b) = &mut proj.backface {
        let db = subcraft_doc::BackfaceCulling::default();
        if planar {
            slider_row_reset(ui, tr("Culling angle"), &mut b.angle_deg, db.angle_deg, |v| egui::Slider::new(v, 0.0..=180.0).suffix("\u{00b0}"))
                .on_hover_text(tr("Surfaces turned further than this from the projection get nothing"));
        }
        slider_row_reset(ui, tr("Culling hardness"), &mut b.hardness, db.hardness, |v| egui::Slider::new(v, 0.0..=1.0))
            .on_hover_text(tr("1 cuts at the angle; lower values fade the projection out before it"));
    }
    if planar {
        let mut on = proj.depth_culling.is_some();
        if check_row_reset(ui, "", tr("Depth culling"), &mut on, Projection::default().depth_culling.is_some()).on_hover_text(tr("Project only on the surface nearest to the projection, not through the model onto what lies behind it")).changed() {
            proj.depth_culling = on.then(subcraft_doc::DepthCulling::default);
        }
        if let Some(d) = &mut proj.depth_culling {
            slider_row_reset(ui, tr("Depth culling hardness"), &mut d.hardness, subcraft_doc::DepthCulling::default().hardness, |v| egui::Slider::new(v, 0.0..=1.0))
                .on_hover_text(tr("1 cuts right behind the nearest surface; lower values fade the projection out with depth"));
        }
    }
    proj.backface != before || proj.depth_culling != depth_before || proj.wrap_edges != wrapped
}

/// Painter's Symmetry group of a fill projection (3D projections only): Enable symmetry, the
/// type (Mirror / Radial) and its settings.
fn symmetry_group(ui: &mut Ui, proj: &mut Projection) -> bool {
    use subcraft_doc::FillSymmetry;
    let before = proj.symmetry;
    let enabled = proj.is_3d();
    egui::CollapsingHeader::new(RichText::new(tr("Symmetry")).font(theme::font_strong(12.0)).color(theme::TEXT())).id_salt("fill_symmetry").default_open(false).show(ui, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            let mut on = !proj.symmetry.is_none();
            let r = ui.checkbox(&mut on, tr("Enable symmetry"));
            let r = crate::widgets::reset_on(ui, r, &mut on, false);
            if !enabled {
                r.on_disabled_hover_text(tr("Symmetry needs a 3D projection (not UV)"));
            } else if r.changed() {
                proj.symmetry = if on { FillSymmetry::mirror() } else { FillSymmetry::None };
            }
            if proj.symmetry.is_none() {
                return;
            }
            let mut radial = matches!(proj.symmetry, FillSymmetry::Radial { .. });
            if prop_row_reset(ui, tr("Symmetry type"), &mut radial, false, |ui, radial| ui.selectable_value(radial, false, tr("Mirror")) | ui.selectable_value(radial, true, tr("Radial"))).changed() {
                proj.symmetry = if radial { FillSymmetry::radial() } else { FillSymmetry::mirror() };
            }
            let axis_row = |ui: &mut Ui, axis: &mut u8, default: u8| {
                prop_row_reset(ui, tr("Axis"), axis, default, |ui, axis| segmented_response(ui, axis, &[(0u8, "X"), (1, "Y"), (2, "Z")]));
            };
            match (&mut proj.symmetry, FillSymmetry::mirror(), FillSymmetry::radial()) {
                (FillSymmetry::Mirror { axis, position }, FillSymmetry::Mirror { axis: d_axis, position: d_position }, _) => {
                    axis_row(ui, axis, d_axis);
                    slider_row_reset(ui, tr("Axis position"), position, d_position, |v| egui::Slider::new(v, 0.0..=1.0));
                }
                (FillSymmetry::Radial { axis, count, flip, center }, _, FillSymmetry::Radial { axis: d_axis, count: d_count, flip: d_flip, center: d_center }) => {
                    axis_row(ui, axis, d_axis);
                    slider_row_reset(ui, tr("Copy count"), count, d_count, |v| egui::Slider::new(v, 1..=FillSymmetry::MAX_COPIES).logarithmic(true));
                    check_row_reset(ui, "", tr("Flip copy"), flip, d_flip).on_hover_text(tr("Mirror every other copy"));
                    for (i, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                        slider_row_reset(ui, &format!("{} {name}", tr("Axis position")), &mut center[i], d_center[i], |v| egui::Slider::new(v, 0.0..=1.0));
                    }
                }
                _ => {}
            }
        });
    });
    proj.symmetry != before
}

/// Tri-planar Hardness 0..1 (1 = hard cut between the three planes), stored as the blend exponent.
fn hardness_row(ui: &mut Ui, proj: &mut Projection) -> bool {
    let mut hardness = proj.hardness();
    let changed = slider_row_reset(ui, tr("Hardness"), &mut hardness, Projection::default().hardness(), |v| egui::Slider::new(v, 0.0..=1.0).max_decimals(3))
        .on_hover_text(tr("How sharply the three projection planes meet: 0 blends them widely, 1 cuts"))
        .changed();
    if changed {
        proj.set_hardness(hardness);
    }
    // Projects made before this option keep it off, so their patterns stay where they were.
    let unique = check_row_reset(ui, tr("Sides"), tr("Different on every side"), &mut proj.triplanar_unique, true)
        .on_hover_text(tr("Each of the six sides shows its own part of the pattern. Off, opposite sides show the same shapes mirrored, which looks like a butterfly on round objects"))
        .changed();
    changed || unique
}

/// Scale "Physical size": the width and height of one repeat on the model in centimeters, with
/// a lock that keeps them equal (like Tiling's).
fn physical_size_rows(ui: &mut Ui, proj: &mut Projection) -> bool {
    let Some(mut size) = proj.physical_size else { return false };
    let mut changed = false;
    let (lo, hi) = Projection::PHYSICAL_SIZE_RANGE;
    let lock_id = ui.id().with("physical_lock");
    let mut locked = ui.data(|d| d.get_temp::<bool>(lock_id)).unwrap_or(size[0] == size[1]);
    let label = ui.add(egui::Label::new(crate::widgets::row_label(tr("Size (cm)"))).sense(egui::Sense::click()))
        .on_hover_text(tr("Width and height of one repeat on the model, in centimeters. The tiling follows the model's real size, so the pattern keeps its scale across texture sets."));
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().interact_size.x = VALUE_W; ui.spacing_mut().button_padding.x = 4.0;
        let sp = ui.spacing().item_spacing.x;
        ui.spacing_mut().slider_width = ((ui.available_width() - 26.0 - 2.0 * sp) / 2.0 - sp - VALUE_W).max(30.0);
        fn slider(v: &mut f32) -> egui::Slider<'_> { egui::Slider::new(v, 1.0..=500.0).logarithmic(true).clamping(egui::SliderClamping::Never).max_decimals(2) }
        if ui.add(slider(&mut size[0])).changed() {
            if locked { size[1] = size[0]; }
            changed = true;
        }
        let lock = ui.add(egui::Button::new(RichText::new(if locked { icons::CHECK } else { icons::X }).font(theme::font(12.0))).selected(locked).min_size(egui::vec2(26.0, 24.0)))
            .on_hover_text(tr("Same size for X and Y; click to set them separately"));
        if lock.clicked() {
            locked = !locked;
            if locked && size[1] != size[0] { size[1] = size[0]; changed = true; }
        }
        changed |= ui.add_enabled(!locked, slider(&mut size[1])).changed();
    }).response;
    let d = Projection::DEFAULT_PHYSICAL_SIZE;
    if crate::reset_row::wants_reset(ui, &label, &row, size != d) {
        size = d;
        changed = true;
    }
    ui.data_mut(|data| data.insert_temp(lock_id, locked));
    if changed {
        proj.physical_size = Some(size.map(|v| v.clamp(lo, hi)));
    }
    changed
}

/// The FILL block of Painter's Properties: Projection / Filtering / UV Wrap / Shape crop /
/// Hardness rows and the collapsible UV transformations group (Scale Tiling or Physical size).
pub(crate) fn fill_properties(ui: &mut Ui, proj: &mut Projection) -> bool {
    let mut changed = false;
    let d = Projection::default();
    changed |= dropdown_row(ui, "projection", tr("Projection"), &mut proj.mode, d.mode,
        &[(ProjectionMode::Uv, "UV projection"), (ProjectionMode::Triplanar, "Tri-planar projection"), (ProjectionMode::Planar, "Planar projection"),
            (ProjectionMode::Spherical, "Spherical projection"), (ProjectionMode::Cylindrical, "Cylindrical projection"), (ProjectionMode::Warp, "Warp projection")], true, "");
    changed |= projection_options(ui, proj);
    changed |= warp_rows(ui, proj);
    if proj.mode == ProjectionMode::Triplanar {
        changed |= hardness_row(ui, proj);
    }
    changed |= wrapped_projection_rows(ui, proj);
    changed |= transform3_group(ui, proj);
    changed |= backface_rows(ui, proj);
    changed |= symmetry_group(ui, proj);
    ui.add_space(4.0);
    egui::CollapsingHeader::new(RichText::new(tr("UV transformations")).font(theme::font_strong(12.0)).color(theme::TEXT())).default_open(true).show(ui, |ui| {
        let mut physical = u8::from(proj.effective_physical_size().is_some());
        let why = tr("Spherical and cylindrical projections repeat by angle, so they only use Tiling");
        if dropdown_row(ui, "scale", tr("Scale"), &mut physical, 0u8, &[(0u8, "Tiling"), (1u8, "Physical size")], proj.supports_physical_size(), why) {
            proj.physical_size = (physical == 1).then_some(Projection::DEFAULT_PHYSICAL_SIZE);
            changed = true;
        }
        if proj.effective_physical_size().is_some() {
            changed |= physical_size_rows(ui, proj);
        } else {
        let lock_id = ui.id().with("tiling_lock");
        let mut locked = ui.data(|d| d.get_temp::<bool>(lock_id)).unwrap_or(proj.scale[0] == proj.scale[1]);
        let tiling_label = ui.add(egui::Label::new(crate::widgets::row_label(tr("Tiling"))).sense(egui::Sense::click()));
        let tiling = ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.x = VALUE_W; ui.spacing_mut().button_padding.x = 4.0;
            let sp = ui.spacing().item_spacing.x;
            let w = ((ui.available_width() - 26.0 - 2.0 * sp) / 2.0 - sp - VALUE_W).max(30.0);
            ui.spacing_mut().slider_width = w;
            let mut sx = proj.scale[0];
            if ui.add(egui::Slider::new(&mut sx, 0.01..=16.0).clamping(egui::SliderClamping::Never).max_decimals(2)).changed() {
                proj.scale[0] = sx;
                if locked { proj.scale[1] = sx; }
                changed = true;
            }
            let lock = ui.add(egui::Button::new(RichText::new(if locked { icons::CHECK } else { icons::X }).font(theme::font(12.0))).selected(locked).min_size(egui::vec2(26.0, 24.0)))
                .on_hover_text(tr("Same tiling for X and Y; click to set them separately"));
            if lock.clicked() {
                locked = !locked;
                if locked && proj.scale[1] != proj.scale[0] { proj.scale[1] = proj.scale[0]; changed = true; }
            }
            let mut sy = proj.scale[1];
            if ui.add_enabled(!locked, egui::Slider::new(&mut sy, 0.01..=16.0).clamping(egui::SliderClamping::Never).max_decimals(2)).changed() {
                proj.scale[1] = sy;
                changed = true;
            }
        }).response;
        if crate::reset_row::wants_reset(ui, &tiling_label, &tiling, proj.scale != d.scale) {
            proj.scale = d.scale;
            changed = true;
        }
        ui.data_mut(|d| d.insert_temp(lock_id, locked));
        }
        changed |= slider_row_reset(ui, tr("Rotation"), &mut proj.rotation_deg, d.rotation_deg, |v| egui::Slider::new(v, -180.0..=180.0).suffix("°")).changed();
        // Painter has no UV Offset for tri-planar (the projection moves in 3D instead).
        if proj.mode != ProjectionMode::Triplanar {
            let offset_label = ui.add(egui::Label::new(crate::widgets::row_label(tr("Offset"))).sense(egui::Sense::click()));
            let offset = ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.x = VALUE_W; ui.spacing_mut().button_padding.x = 4.0;
                let sp = ui.spacing().item_spacing.x;
                ui.spacing_mut().slider_width = ((ui.available_width() - sp) / 2.0 - sp - VALUE_W).max(30.0);
                changed |= ui.add(egui::Slider::new(&mut proj.offset[0], -1.0..=1.0).clamping(egui::SliderClamping::Never).max_decimals(3)).changed();
                changed |= ui.add(egui::Slider::new(&mut proj.offset[1], -1.0..=1.0).clamping(egui::SliderClamping::Never).max_decimals(3)).changed();
            }).response;
            if crate::reset_row::wants_reset(ui, &offset_label, &offset, proj.offset != d.offset) {
                proj.offset = d.offset;
                changed = true;
            }
        }
        if matches!(proj.mode, ProjectionMode::Planar | ProjectionMode::Spherical | ProjectionMode::Cylindrical | ProjectionMode::Warp) {
            changed |= prop_row_reset(ui, tr("Axis"), &mut proj.planar_axis, d.planar_axis, |ui, axis| segmented_response(ui, axis, &[(0u8, "X"), (1, "Y"), (2, "Z")])).changed();
        }
        // Painter's Mirror on X / Y: the texture flipped about the tile's centre.
        prop_row(ui, "Mirror", |ui| {
            for (axis, label) in [(0usize, "X"), (1, "Y")] {
                if ui.button(label).on_hover_text(format!("Mirror the texture along {label}")).clicked() {
                    *proj = crate::uv_gizmo::mirrored(proj, axis);
                    changed = true;
                }
            }
        });
        let default = reset_transform(proj);
        if *proj != default && ui.small_button(tr("Reset tiling, offset and rotation")).clicked() { *proj = default; changed = true; }
    });
    changed
}

/// `proj` with its tiling, rotation and offset back at their defaults; the projection mode and
/// its options (axis, filtering, wrap, crop, hardness) are kept.
fn reset_transform(proj: &Projection) -> Projection {
    let d = Projection::default();
    Projection { scale: d.scale, rotation_deg: d.rotation_deg, offset: d.offset, ..*proj }
}

/// The MATERIAL block's channel buttons in Painter's order and lower-case short names, plus the
/// material-mode box beneath them (disabled: SubCraft has no material resource slot yet).
pub(crate) fn material_buttons(ui: &mut Ui, states: &[(ChannelKind, bool)], addable: &[ChannelKind]) -> Option<ChannelAction> {
    const ORDER: [ChannelKind; 7] = [ChannelKind::BaseColor, ChannelKind::Metallic, ChannelKind::Roughness, ChannelKind::Normal, ChannelKind::Height, ChannelKind::AmbientOcclusion, ChannelKind::Emissive];
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 6.0);
        // The usual seven first, then every other channel the texture set has (Opacity and the
        // rest), so each one can be toggled on a fill layer.
        let extra = states.iter().map(|s| s.0).filter(|k| !ORDER.contains(k));
        for kind in ORDER.into_iter().chain(extra) {
            let state = states.iter().find(|s| s.0 == kind).map(|s| s.1);
            let can_add = state.is_none() && addable.contains(&kind);
            let r = ui.add_enabled(state.is_some() || can_add, egui::Button::new(RichText::new(kind.short_name()).font(theme::font(12.0)).color(if state == Some(true) { theme::TEXT() } else { theme::TEXT_DIM() }))
                .selected(state == Some(true)).min_size(egui::vec2(38.0, 22.0)))
                .on_hover_text(format!("{} · Click: toggle · Alt+click: only this channel", kind.display_name()));
            if r.clicked() {
                clicked = Some(if state.is_some() { ChannelAction::Toggle(kind, ui.input(|i| i.modifiers.alt)) } else { ChannelAction::Add(kind) });
            }
        }
    });
    ui.add_space(6.0);
    egui::Frame::new().fill(theme::BG_2()).stroke(egui::Stroke::new(1.0, theme::BORDER())).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Material mode").font(theme::font_strong(12.0)).color(theme::TEXT()));
            ui.label(RichText::new("No Resource Selected").font(theme::font(11.5)).color(theme::TEXT_DIM()));
        });
    }).response.on_hover_text("Material resources are not supported yet: each channel below has its own source");
    ui.add_space(4.0);
    clicked
}

/// The modes [`projection_editor`] offers when the projection is in `current`. Warp's grid is
/// only edited in the 3D view for a fill layer's own projection; on masks, fill effects and the
/// brush material it is listed only while already set (so the panel shows it and can leave it).
pub(crate) fn editor_modes(current: ProjectionMode) -> Vec<(ProjectionMode, &'static str)> {
    let mut modes = vec![(ProjectionMode::Uv, "UV"), (ProjectionMode::Triplanar, "Tri-planar"), (ProjectionMode::Planar, "Planar"), (ProjectionMode::Spherical, "Sphere"), (ProjectionMode::Cylindrical, "Cylinder")];
    if current == ProjectionMode::Warp {
        modes.push((ProjectionMode::Warp, "Warp"));
    }
    modes
}

/// Mode / scale / rotation (+ sharpness or axis) editor shared by image masks, fill effects and
/// the brush material (fill layers use [`fill_properties`]).
pub(crate) fn projection_editor(ui: &mut Ui, proj: &mut Projection) -> bool {
    let mut changed = false;
    let d = Projection::default();
    let modes = editor_modes(proj.mode);
    changed |= prop_row_reset(ui, tr("Mode"), &mut proj.mode, d.mode, |ui, mode| segmented_response(ui, mode, &modes)).changed();
    // Tiling: X and Y linked by default (lock), separate when unlocked. The lock is UI state,
    // remembered per editor; it starts unlocked if the two values already differ.
    let lock_id = ui.id().with("tiling_lock");
    let mut locked = ui.data(|d| d.get_temp::<bool>(lock_id)).unwrap_or(proj.scale[0] == proj.scale[1]);
    changed |= prop_row_reset(ui, tr("Tiling"), &mut proj.scale, d.scale, |ui, scale| {
        fn tiling(v: &mut f32) -> egui::DragValue<'_> {
            egui::DragValue::new(v).speed(0.05).range(0.01..=256.0).max_decimals(2)
        }
        let mut r = if locked {
            let r = ui.add(tiling(&mut scale[0])).on_hover_text(tr("Repeats across the surface (X and Y together)"));
            if r.changed() {
                scale[1] = scale[0];
            }
            r
        } else {
            ui.label(RichText::new("X").color(TEXT_DIM()));
            let x = ui.add(tiling(&mut scale[0]));
            ui.label(RichText::new("Y").color(TEXT_DIM()));
            x | ui.add(tiling(&mut scale[1]))
        };
        // The Link box is not part of the reset (it is a view option).
        if ui.checkbox(&mut locked, tr("Link")).on_hover_text(tr("Same tiling for X and Y; untick to set them separately")).changed() && locked && scale[1] != scale[0] {
            scale[1] = scale[0];
            r.mark_changed();
        }
        r
    }).changed();
    ui.data_mut(|d| d.insert_temp(lock_id, locked));
    changed |= slider_row_reset(ui, tr("Rotation"), &mut proj.rotation_deg, d.rotation_deg, |v| egui::Slider::new(v, -180.0..=180.0).suffix("°")).changed();
    if proj.mode != ProjectionMode::Triplanar {
        changed |= prop_row_reset(ui, tr("Offset"), &mut proj.offset, d.offset, |ui, offset| {
            fn field(v: &mut f32) -> egui::DragValue<'_> {
                egui::DragValue::new(v).speed(0.005).range(-16.0..=16.0).max_decimals(3)
            }
            ui.label(RichText::new("X").color(TEXT_DIM()));
            let x = ui.add(field(&mut offset[0]));
            ui.label(RichText::new("Y").color(TEXT_DIM()));
            x | ui.add(field(&mut offset[1]))
        }).changed();
    }
    if proj.mode == ProjectionMode::Triplanar {
        changed |= hardness_row(ui, proj);
    }
    if matches!(proj.mode, ProjectionMode::Planar | ProjectionMode::Spherical | ProjectionMode::Cylindrical | ProjectionMode::Warp) {
        changed |= prop_row_reset(ui, tr("Axis"), &mut proj.planar_axis, d.planar_axis, |ui, axis| segmented_response(ui, axis, &[(0u8, "X"), (1, "Y"), (2, "Z")])).changed();
    }
    changed |= wrapped_projection_rows(ui, proj);
    changed |= transform3_group(ui, proj);
    changed |= backface_rows(ui, proj);
    changed |= symmetry_group(ui, proj);
    let default = reset_transform(proj);
    if *proj != default && ui.small_button(tr("Reset tiling, offset and rotation")).clicked() {
        *proj = default;
        changed = true;
    }
    changed
}

#[cfg(test)]
mod generator_tests {
    use super::*;
    #[test]
    fn channel_buttons_solo_hide_rows_and_rotation_sits_directly_below_tiling() {
        let ctx = egui::Context::default(); theme::apply(&ctx);
        let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::plane(2., 1), 128), None);
        state.session.execute(Command::AddLayer(subcraft_app::NewLayer::Fill)).unwrap();
        let layer = state.session.selection().layer.unwrap();
        state.session.execute(Command::ToggleFillChannel { layer, effect: None, channel: ChannelKind::BaseColor, solo: true }).unwrap();
        let draw = |state: &mut UiState, events, modifiers| {
            let mut events: Vec<egui::Event> = events; events.insert(0, egui::Event::ModifiersChanged(modifiers));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(430., 1100.))), events, ..Default::default() }, |ui| show(state, ui));
            out.textures_delta.clear(); out
        };
        draw(&mut state, vec![], Default::default());
        let out = draw(&mut state, vec![], Default::default());
        let pos = |out: &egui::FullOutput, text: &str| out.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size()*0.5), _ => None });
        assert!(pos(&out, "Base Color").is_some() && pos(&out, "Height").is_none());
        assert!(pos(&out, "Tiling").unwrap().y < pos(&out, "Rotation").unwrap().y);
        assert!(pos(&out, "Rotation").unwrap().y < pos(&out, "Offset").unwrap().y);
        let p = pos(&out, "height").unwrap(); let modifiers = egui::Modifiers { alt: true, ..Default::default() };
        let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers };
        draw(&mut state, vec![egui::Event::PointerMoved(p), button(true)], modifiers);
        draw(&mut state, vec![button(false)], modifiers);
        let out = draw(&mut state, vec![], Default::default());
        assert!(pos(&out, "Height").is_some() && pos(&out, "Base Color").is_none());
    }
    #[test]
    fn generator_next_seed_dispatches_a_undoable_edit_and_shows_pattern_size() {
        let ctx = egui::Context::default(); theme::apply(&ctx);
        let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::plane(2., 1), 128), None);
        let layer = state.session.selection().layer.unwrap();
        state.session.execute(Command::AddMask { layer, white: false }).unwrap();
        state.session.execute(Command::AddMaskEffect { layer, kind: MaskEffectKind::Generator(Generator::new(GeneratorKind::Edges)) }).unwrap();
        let draw = |state: &mut UiState, events| {
            let mut commands = Vec::new(); let effect = state.session.selected_layer().unwrap().mask.as_ref().unwrap().effects[0].clone();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 1000.))), events, ..Default::default() }, |ui| effect_editor(ui, state, layer, &effect, &mut commands));
            out.textures_delta.clear(); (out, commands)
        };
        let (out, _) = draw(&mut state, vec![]);
        assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Pattern size")));
        for label in ["Natural edge wear", "Spread", "Variation"] {
            assert!(out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == label)));
        }
        let pos = out.shapes.iter().find_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == "Next" => Some(t.pos + t.galley.size()*0.5), _ => None }).unwrap();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        draw(&mut state, vec![egui::Event::PointerMoved(pos), button(true)]);
        let (_, commands) = draw(&mut state, vec![button(false)]);
        assert_eq!(commands.len(), 1);
        for command in commands { state.session.execute(command).unwrap(); }
        let seed = |state: &UiState| match state.session.selected_layer().unwrap().mask.as_ref().unwrap().effects[0].kind { MaskEffectKind::Generator(g) => g.noise.seed, _ => panic!() };
        assert_eq!(seed(&state), 2); state.session.execute(Command::Undo).unwrap(); assert_eq!(seed(&state), 1);
    }
    /// Issue #818: picking another Pattern in a mask Fill effect's dropdown (Procedural on) must
    /// dispatch the edit; it stayed on Clouds because the dropdown's response is never "changed".
    #[test]
    fn mask_fill_pattern_dropdown_changes_the_pattern() {
        let ctx = egui::Context::default(); theme::apply(&ctx);
        let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::plane(2., 1), 128), None);
        let layer = state.session.selection().layer.unwrap();
        state.session.execute(Command::AddMask { layer, white: false }).unwrap();
        let kind = MaskEffectKind::Fill { value: 1.0, procedural: Some(ProceduralParams::new(ProceduralKind::Clouds)), projection: Projection::default() };
        state.session.execute(Command::AddMaskEffect { layer, kind }).unwrap();
        let draw = |state: &mut UiState, events| {
            let mut commands = Vec::new(); let effect = state.session.selected_layer().unwrap().mask.as_ref().unwrap().effects[0].clone();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 1000.))), events, ..Default::default() }, |ui| effect_editor(ui, state, layer, &effect, &mut commands));
            out.textures_delta.clear(); (out, commands)
        };
        let pos = |out: &egui::FullOutput, text: &str| out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size()*0.5), _ => None }).last();
        let click = |state: &mut UiState, p: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            draw(state, vec![egui::Event::PointerMoved(p), button(true)]);
            draw(state, vec![button(false)])
        };
        let (out, _) = draw(&mut state, vec![]);
        let (_, commands) = click(&mut state, pos(&out, "Clouds").expect("Pattern dropdown"));
        assert!(commands.is_empty(), "opening the dropdown is not an edit");
        let (out, _) = draw(&mut state, vec![]);
        let (_, commands) = click(&mut state, pos(&out, "Grunge").expect("open Pattern list"));
        assert_eq!(commands.len(), 1, "picking a pattern must dispatch an edit");
        for command in commands { state.session.execute(command).unwrap(); }
        let pattern = |state: &UiState| match &state.session.selected_layer().unwrap().mask.as_ref().unwrap().effects[0].kind { MaskEffectKind::Fill { procedural: Some(p), .. } => p.kind, _ => panic!() };
        assert_eq!(pattern(&state), ProceduralKind::Grunge);
        state.session.execute(Command::Undo).unwrap();
        assert_eq!(pattern(&state), ProceduralKind::Clouds);
    }
    /// Each generator kind shows the Painter controls it uses; Spread is offered for every Edges
    /// generator (also one made without natural wear, like the smart materials' chip lines).
    #[test]
    fn generator_controls_follow_the_kind_and_spread_is_always_offered_for_edges() {
        let ctx = egui::Context::default(); theme::apply(&ctx);
        let labels = |g: Generator| -> Vec<String> {
            let mut state = UiState::new(subcraft_app::Session::new(subcraft_mesh::primitives::plane(2., 1), 128), None);
            let layer = state.session.selection().layer.unwrap();
            state.session.execute(Command::AddMask { layer, white: false }).unwrap();
            state.session.execute(Command::AddMaskEffect { layer, kind: MaskEffectKind::Generator(g) }).unwrap();
            let effect = state.session.selected_layer().unwrap().mask.as_ref().unwrap().effects[0].clone();
            let mut commands = Vec::new();
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420., 1400.))), ..Default::default() }, |ui| effect_editor(ui, &mut state, layer, &effect, &mut commands));
            out.textures_delta.clear();
            assert!(commands.is_empty(), "drawing alone must not edit the generator");
            out.shapes.iter().filter_map(|s| match &s.shape { egui::Shape::Text(t) => Some(t.galley.text().to_string()), _ => None }).collect()
        };
        let has = |l: &[String], s: &str| l.iter().any(|t| t == s);
        let dirt = labels(Generator::new(GeneratorKind::Cavity));
        for s in ["Dirt Level", "Dirt Contrast", "Grunge Amount", "Edges Masking", "Grunge Floor", "Grunge map", "Grain"] { assert!(has(&dirt, s), "Dirt lacks {s}"); }
        for s in ["Spread", "Ambient Occlusion Masking", "Curvature Weight", "Edges Smoothness", "Level", "Softness"] { assert!(!has(&dirt, s), "Dirt shows {s}"); }
        let wear = labels(Generator::new(GeneratorKind::Edges));
        for s in ["Wear Level", "Wear Contrast", "Grunge Amount", "Spread", "Variation", "Ambient Occlusion Masking", "Curvature Weight", "Edges Smoothness", "Grunge map", "Grain"] { assert!(has(&wear, s), "Edges lacks {s}"); }
        assert!(!has(&wear, "Edges Masking"));
        let ao = labels(Generator::new(GeneratorKind::AmbientOcclusion));
        for s in ["Balance", "Contrast", "Breakup"] { assert!(has(&ao, s), "AO lacks {s}"); }
        for s in ["Grunge map", "Edges Masking", "Spread"] { assert!(!has(&ao, s), "AO shows {s}"); }
        let mut chips = Generator::new(GeneratorKind::Edges);
        chips.edge_spread = None;
        let chips = labels(chips);
        assert!(has(&chips, "Spread"), "Spread must stay visible without natural wear");
        for s in ["Variation", "Ambient Occlusion Masking", "Grain"] { assert!(!has(&chips, s), "legacy Edges shows {s}, which it ignores"); }
        let top = labels(Generator::new(GeneratorKind::Directional));
        assert!(has(&top, "Grain") && has(&top, "Level") && !has(&top, "Spread") && !has(&top, "Edges Masking"));
    }
}

/// The Name field of a mask anchor point. The text being typed lives in egui memory while the
/// field has focus: rebuilt from the effect every frame, each typed character was gone by the next
/// frame and the anchor could not be renamed at all. True when a new name was committed.
pub(crate) fn anchor_name_field(ui: &mut Ui, id: subcraft_core::EffectId, name: &mut String) -> bool {
    let buffer = egui::Id::new(("mask_anchor_name", id));
    let mut text: String = ui.data(|d| d.get_temp(buffer)).unwrap_or_else(|| name.clone());
    let r = ui.text_edit_singleline(&mut text);
    if r.has_focus() { ui.data_mut(|d| d.insert_temp(buffer, text.clone())); } else { ui.data_mut(|d| d.remove_temp::<String>(buffer)); }
    if r.lost_focus() && !text.trim().is_empty() && text.trim() != name.as_str() {
        *name = text.trim().to_string();
        return true;
    }
    false
}

#[cfg(test)]
mod anchor_name_tests {
    use super::*;

    /// QA 2026-11: typing in a mask anchor's Name field did nothing.
    #[test]
    fn typing_a_name_and_pressing_enter_renames_the_anchor() {
        let ctx = egui::Context::default();
        let id = subcraft_core::EffectId::new();
        let mut name = String::from("Anchor 1");
        let mut renamed = false;
        let frame = |events: Vec<egui::Event>, name: &mut String, renamed: &mut bool| {
            let mut out = ctx.run_ui(egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 200.0))), ..Default::default() }, |ui| {
                *renamed |= anchor_name_field(ui, id, name);
            });
            out.textures_delta.clear();
        };
        frame(vec![], &mut name, &mut renamed);
        let at = egui::pos2(30.0, 12.0);
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(vec![egui::Event::PointerMoved(at), press(true)], &mut name, &mut renamed);
        frame(vec![press(false)], &mut name, &mut renamed);
        frame(vec![egui::Event::Text(" edges".into())], &mut name, &mut renamed);
        frame(vec![], &mut name, &mut renamed);
        assert!(!renamed, "nothing is committed while typing");
        frame(vec![egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }], &mut name, &mut renamed);
        frame(vec![], &mut name, &mut renamed);
        assert!(renamed, "Enter commits the typed name");
        // The text lands where the click put the cursor, so only its presence is checked.
        assert!(name.contains("edges") && name.len() == "Anchor 1 edges".len(), "{name:?}");
    }
}

#[cfg(test)]
mod levels_handle_tests {
    use super::*;
    use subcraft_doc::LevelsRange;

    fn frame(ctx: &egui::Context, r: &mut LevelsRange, input: Vec<egui::Event>) -> (bool, Vec<egui::epaint::ClippedShape>, egui::Pos2) {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), events: input, ..Default::default() };
        let mut changed = false;
        let mut origin = egui::Pos2::ZERO;
        let mut out = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| {
                ui.set_width(320.0);
                origin = ui.cursor().min;
                changed |= histogram_strip(ui, egui::Id::new("t_in"), &[1, 4, 9, 4, 1], r);
                changed |= output_strip(ui, egui::Id::new("t_out"), r);
            });
        });
        out.textures_delta.clear();
        (changed, out.shapes, origin)
    }

    #[test]
    fn levels_strips_draw_five_handles_and_dragging_the_midtone_sets_the_gamma() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut r = LevelsRange::default();
        let (changed, shapes, origin) = frame(&ctx, &mut r, Vec::new());
        assert!(!changed);
        let triangles = shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Path(p) if p.points.len() == 3)).count();
        assert_eq!(triangles, 5, "low / midtone / high on the input, low / high on the output");
        // Press on the midtone (the middle of the 320 px input strip) and drag left.
        let mid = origin + egui::vec2(160.0, 20.0);
        let to = origin + egui::vec2(80.0, 20.0);
        let press = egui::Event::PointerButton { pos: mid, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() };
        let _ = frame(&ctx, &mut r, vec![egui::Event::PointerMoved(mid), press]);
        let mut any = false;
        for i in 1..=6 {
            let p = mid + (to - mid) * (i as f32 / 6.0);
            any |= frame(&ctx, &mut r, vec![egui::Event::PointerMoved(p)]).0;
        }
        let release = egui::Event::PointerButton { pos: to, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() };
        let _ = frame(&ctx, &mut r, vec![release]);
        assert!(any, "the drag reports a change");
        assert!(r.gamma > 1.2, "midtone dragged left: gamma {} > 1 (darker)", r.gamma);
        assert_eq!((r.in_low, r.in_high), (0.0, 1.0), "only the midtone moved");
    }
}

#[cfg(test)]
mod material_button_tests {
    use super::*;

    #[test]
    fn fill_material_buttons_include_opacity_and_other_set_channels() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let states = [(ChannelKind::BaseColor, true), (ChannelKind::Roughness, false), (ChannelKind::Opacity, true)];
        let mut first = ctx.run_ui(Default::default(), |ui| { let _ = material_buttons(ui, &states, &[]); });
        first.textures_delta.clear();
        let mut out = ctx.run_ui(Default::default(), |ui| { let _ = material_buttons(ui, &states, &[]); });
        out.textures_delta.clear();
        let has = |t: &str| out.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(g) if g.galley.text() == t));
        assert!(has(ChannelKind::Opacity.short_name()), "Opacity gets a toggle on fill layers");
        assert!(has(ChannelKind::BaseColor.short_name()));
    }
}

#[cfg(test)]
mod warp_mode_tests {
    use super::*;

    /// QA 2026-11: masks, fill effects and the brush material offered Warp, whose grid can only
    /// be edited for a fill layer's own projection: picking it left a flat grid with no editor.
    #[test]
    fn warp_is_offered_only_where_its_grid_can_be_edited() {
        for mode in [ProjectionMode::Uv, ProjectionMode::Triplanar, ProjectionMode::Planar, ProjectionMode::Spherical, ProjectionMode::Cylindrical] {
            let modes = editor_modes(mode);
            assert!(modes.iter().all(|(m, _)| *m != ProjectionMode::Warp), "{mode:?}: {modes:?}");
            assert!(modes.iter().any(|(m, _)| *m == mode), "{mode:?} is listed");
        }
        assert!(editor_modes(ProjectionMode::Warp).iter().any(|(m, _)| *m == ProjectionMode::Warp), "a Warp set elsewhere still shows");
        // Drawn: no Warp button for a mask's planar projection; fill layers keep Warp.
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut proj = Projection { mode: ProjectionMode::Planar, ..Projection::default() };
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            projection_editor(ui, &mut proj);
        });
        out.textures_delta.clear();
        let text = format!("{:?}", out.shapes);
        assert!(text.contains("Planar") && !text.contains("Warp"), "the editor draws no Warp button");
        let source = include_str!("properties.rs");
        let fill = &source[source.find("pub(crate) fn fill_properties").unwrap()..];
        assert!(fill[..fill.find("\n}").unwrap()].contains("(ProjectionMode::Warp, \"Warp projection\")"), "fill layers keep Warp");
    }
}

#[cfg(test)]
mod generator_choice_tests {
    use super::*;

    /// Issue #733 follow-up: the Generator dropdown lists the additional ID maps that are baked,
    /// keeps one that is chosen but no longer baked, and adds nothing when there are none.
    #[test]
    fn generator_dropdown_lists_baked_extra_id_maps() {
        let base = all_generator_kinds();
        assert_eq!(generator_kind_choices(GeneratorKind::Edges, &[]), base);
        let with = generator_kind_choices(GeneratorKind::Edges, &[MeshMapKind::Id3, MeshMapKind::Id2]);
        assert_eq!(with.len(), base.len() + 2);
        assert_eq!(&with[base.len()..], &[GeneratorKind::MeshMap(MeshMapKind::Id2), GeneratorKind::MeshMap(MeshMapKind::Id3)], "slot order");
        let kept = generator_kind_choices(GeneratorKind::MeshMap(MeshMapKind::Id5), &[]);
        assert_eq!(kept.last(), Some(&GeneratorKind::MeshMap(MeshMapKind::Id5)), "the chosen map stays listed");
        assert!(!base.iter().any(|k| matches!(k, GeneratorKind::MeshMap(m) if m.extra_id_index().is_some())));
    }
}
