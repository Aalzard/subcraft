//! Pen editing controller. Front ends translate hits/gestures to UV coordinates; this module
//! owns drafts, UUID edits, style, raster jobs, cancellation and history commits.
use glam::Vec2;
use subcraft_core::AnchorId;
use subcraft_doc::{Layer, LayerContent, PenAnchor, PenPath};
use subcraft_paint::pen::PenRasterizer;
use crate::{Command, CommandError, Selection, Session};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle { Anchor, Incoming, Outgoing }

/// Draw the raster of every pen path layer in `texture_sets` again (after a resolution change).
/// A path's width is independent of the resolution and its raster is only a cache: resampled,
/// a path taken from 512 to 4096 stayed blurred until its next edit, and was exported that way.
pub(crate) fn refresh_path_rasters(doc: &mut subcraft_doc::Document, resources: &subcraft_doc::ResourceStore, texture_sets: &[subcraft_core::TextureSetId], scene: &crate::session::Scene) {
    for ts in doc.texture_sets.iter_mut().filter(|ts| texture_sets.contains(&ts.id)) {
        let resolution = ts.resolution;
        let slot = ts.material_slot;
        redraw_path_layers(&mut ts.layers, resolution, resources, Some((scene, slot)));
    }
}

/// Draw the raster of every pen path layer in `layers` (and their folders) at `resolution`.
/// `surface` is the model and the material slot of the layers' texture set, for paths whose
/// stamps lie on the surface.
pub(crate) fn redraw_path_layers(layers: &mut [std::sync::Arc<Layer>], resolution: u32, resources: &subcraft_doc::ResourceStore, surface: Option<(&crate::session::Scene, u32)>) {
    use std::sync::Arc;
    fn walk(layers: &mut [Arc<Layer>], resolution: u32, resources: &subcraft_doc::ResourceStore, surface: Option<(&crate::session::Scene, u32)>) {
        for layer in layers {
            let needs = match &layer.content {
                LayerContent::Paint(p) => p.path.is_some(),
                LayerContent::Group(g) => !g.children.is_empty(),
                LayerContent::Fill(_) => false,
            };
            if !needs { continue; }
            match &mut Arc::make_mut(layer).content {
                LayerContent::Paint(p) => {
                    let Some(path) = p.path.clone() else { continue };
                    // The images first: a surface ribbon's copies are as long as its image.
                    let raster = PenRasterizer::new(&path, resolution).map(|r| r.with_path_images(|id| resources.bitmap(id).cloned())).and_then(|r| match surface {
                        Some((scene, slot)) => r.with_surface(&scene.mesh, &scene.bvh, slot),
                        None => Ok(r),
                    });
                    match raster {
                        Ok(mut raster) => {
                            raster.run();
                            if let Some(images) = raster.finish() { p.channels = images; }
                        }
                        Err(e) => log::warn!("pen path not redrawn: {e}"),
                    }
                }
                LayerContent::Group(g) => walk(&mut g.children, resolution, resources, surface),
                LayerContent::Fill(_) => {}
            }
        }
    }
    walk(layers, resolution, resources, surface);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PenHit { pub anchor: AnchorId, pub handle: Handle }

#[derive(Clone)]
struct Edit {
    layer: Layer,
    path: PenPath,
    new: bool,
    resolution: u32,
    scene: std::sync::Arc<subcraft_mesh::Mesh>,
    selection: Selection,
    handle: Option<PenHit>,
    label: &'static str,
    /// The layer's new name, set with the path (a row restyled with another stitch).
    rename: Option<String>,
}

struct Pending { edit: Edit, raster: PenRasterizer }

/// What a new path is drawn with instead of a plain stroke of the brush: a stitch preset and
/// the project resource of its tip ([`crate::stitch::style`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PenStyle {
    pub stitch: &'static crate::stitch::Stitch,
    pub tip: Option<subcraft_core::ResourceId>,
}

#[derive(Default)]
pub struct PenEditor {
    selected: Option<AnchorId>,
    /// More selected points besides `selected` (rectangle selection, Ctrl+A); dragging one of
    /// them moves them all, Delete removes them all.
    extra: Vec<AnchorId>,
    domain: Option<Selection>,
    gesture: Option<Edit>,
    pending: std::collections::VecDeque<Pending>,
    new_on_click: bool,
    /// The current gesture added its point (rather than grabbing an existing one).
    new_point: bool,
    /// New paths are drawn with this style (the Pen tool's Stitch choice); `None` is a plain
    /// stroke of the brush.
    pub style: Option<PenStyle>,
    /// New paths are ribbons of this stitch tile (colour, height and normal images). It wins
    /// over `style`.
    pub tile: Option<crate::stitch::TileStyle>,
}

fn error(s: impl Into<String>) -> CommandError { CommandError::Invalid(s.into()) }

fn surface_uv(session: &Session, pick: &crate::Pick) -> Vec2 {
    let mesh = &session.scene().mesh;
    let indices = &mesh.indices[pick.triangle as usize * 3..][..3];
    let (_, offset) = subcraft_mesh::uv_raster::wrap_to_tile([mesh.uvs[indices[0] as usize], mesh.uvs[indices[1] as usize], mesh.uvs[indices[2] as usize]]);
    pick.uv - Vec2::new(offset[0] as f32, offset[1] as f32)
}

fn stored_path(session: &Session) -> Option<&PenPath> {
    let LayerContent::Paint(p) = &session.selected_layer()?.content else { return None; };
    p.path.as_ref()
}

impl PenEditor {
    pub fn selected_anchor(&self) -> Option<AnchorId> { self.selected }

    /// Every selected point, the main one (whose tangents show) first.
    pub fn selected_anchors(&self) -> Vec<AnchorId> {
        let mut ids: Vec<AnchorId> = self.selected.into_iter().collect();
        for &id in &self.extra {
            if !ids.contains(&id) { ids.push(id); }
        }
        ids
    }

    pub fn is_selected(&self, id: AnchorId) -> bool { self.selected == Some(id) || self.extra.contains(&id) }

    fn set_selected(&mut self, id: Option<AnchorId>) { self.selected = id; self.extra.clear(); }

    /// Select points `ids` (a rectangle selection): instead of the selection, or added to it with
    /// `add` (Shift). The last one becomes the main point. Points not in the path are ignored.
    pub fn select_points(&mut self, session: &Session, ids: &[AnchorId], add: bool) {
        let Some(path) = self.preview(session) else { return };
        let mut chosen: Vec<AnchorId> = if add { self.selected_anchors() } else { Vec::new() };
        for a in &path.anchors {
            if ids.contains(&a.id) && !chosen.contains(&a.id) { chosen.push(a.id); }
        }
        chosen.retain(|id| path.anchors.iter().any(|a| a.id == *id));
        self.selected = chosen.pop(); self.extra = chosen;
        // A click on the model after a selection edits the path instead of starting a new one.
        if self.selected.is_some() { self.new_on_click = false; }
    }

    /// Select every point of the path on screen (Ctrl+A); the last point stays the main one.
    pub fn select_all(&mut self, session: &Session) {
        let ids: Vec<AnchorId> = self.preview(session).map(|p| p.anchors.iter().map(|a| a.id).collect()).unwrap_or_default();
        self.select_points(session, &ids, false);
    }
    pub fn is_editing(&self) -> bool { self.gesture.is_some() }
    /// Whether the current gesture moves a point (not a tangent handle).
    pub fn dragging_anchor(&self) -> bool { self.gesture.as_ref().and_then(|g| g.handle).is_some_and(|h| h.handle == Handle::Anchor) }
    pub fn is_pending(&self) -> bool { !self.pending.is_empty() }
    pub fn progress(&self) -> f32 { self.pending.front().map_or(1.0, |p| p.raster.progress()) }

    pub fn preview<'a>(&'a self, session: &'a Session) -> Option<&'a PenPath> {
        let edit = self.gesture.as_ref().or_else(|| self.pending.back().map(|p| &p.edit));
        if let Some(edit) = edit && edit.matches_selection(session) && edit.scene_valid(session) { return Some(&edit.path); }
        stored_path(session)
    }

    pub fn cancel(&mut self) {
        self.gesture = None; self.pending.clear(); self.set_selected(None); self.new_on_click = true;
    }

    /// Undo an uncommitted gesture, leaving earlier queued gestures to finish normally.
    pub fn undo_pending(&mut self, session: &Session) {
        if self.gesture.take().is_none() { self.pending.pop_back(); }
        self.set_selected(self.preview(session).and_then(|p| p.anchors.last()).map(|a| a.id));
    }

    /// Painter's New path: the next click starts a new path layer in the selection as it is now.
    pub fn new_path(&mut self, session: &Session) {
        if self.pending.is_empty() && self.domain != Some(session.selection()) {
            self.cancel(); self.domain = Some(session.selection());
        }
        self.finish_path();
    }
    /// The next click on the model adds a point to the selected path (it was not finished
    /// with Enter / New path).
    pub fn adds_to_selected(&self) -> bool { !self.new_on_click }
    /// Finish adding points without discarding a raster job already in progress.
    pub fn finish_path(&mut self) { self.set_selected(None); self.new_on_click = true; }

    fn edit(&mut self, session: &Session, force_new: bool) -> Result<Edit, CommandError> {
        if session.is_stroking() { return Err(CommandError::StrokeInProgress); }
        if self.pending.back().is_some_and(|p| !p.edit.matches_selection(session)) { return Err(error("wait for the current path to finish drawing")); }
        if !force_new && let Some(pending) = self.pending.back() {
            let mut edit = pending.edit.clone();
            let LayerContent::Paint(p) = &mut edit.layer.content else { unreachable!() };
            p.path = Some(edit.path.clone());
            edit.new = false; edit.handle = None; edit.label = "Edit pen path";
            return Ok(edit);
        }
        if self.domain != Some(session.selection()) {
            self.cancel(); self.domain = Some(session.selection());
            // A selected saved path is immediately editable after a project/selection change.
            self.new_on_click = false;
        }
        if !force_new && let Some(path) = stored_path(session) {
            return Ok(Edit { layer: session.selected_layer().unwrap().clone(), path: path.clone(), new: false, resolution: session.selected_texture_set().resolution, scene: session.scene().mesh.clone(), selection: session.selection(), handle: None, label: "Edit pen path", rename: None });
        }
        let (path, name) = self.styled_path(session);
        path.validate().map_err(error)?;
        let ts = session.selected_texture_set();
        let mut layer = Layer::new_paint(name, ts);
        layer.parts = session.selected_layer().and_then(|l| l.parts.clone());
        Ok(Edit { layer, path, new: true, resolution: ts.resolution, scene: session.scene().mesh.clone(), selection: session.selection(), handle: None, label: "New pen path", rename: None })
    }

    /// A new path without points, as the next click would start it, and the name of its layer:
    /// the chosen stitch tile or stitch, or a plain stroke of the brush.
    pub fn styled_path(&self, session: &Session) -> (PenPath, &'static str) {
        let ts = session.selected_texture_set(); let brush = &session.brush;
        let values = brush.material.channels.iter().filter(|(k, v)| v.enabled && ts.has_channel(**k)).map(|(&k, v)| (k, v.value)).collect();
        let mut path = PenPath { anchors: Vec::new(), closed: false, radius: (brush.settings.size * 0.005).clamp(0.00001, 0.5), hardness: brush.settings.hardness.clamp(0.0, 1.0), opacity: brush.settings.stroke_opacity.clamp(0.0, 1.0), values, kind: Default::default(), stamp: None, ribbon: None };
        // A stitch style: its own width, tip, spacing and thread values, whatever the brush is.
        if let Some(style) = self.style.filter(|_| self.tile.is_none()) {
            path.radius = style.stitch.radius();
            path.opacity = 1.0;
            // Only the thread's channels, unless the texture set has none of them.
            let brush_values = std::mem::take(&mut path.values);
            style.stitch.apply_to_path(&mut path, style.tip, |k| ts.has_channel(k));
            if path.values.is_empty() { path.values = brush_values; }
        }
        if let Some(tile) = self.tile {
            path.radius = tile.radius();
            path.opacity = 1.0;
            tile.apply_to_path(&mut path, |k| ts.has_channel(k));
        }
        (path, if self.tile.is_some() { "Stitch tile" } else { self.style.map_or("Pen path", |s| s.stitch.name) })
    }

    pub fn begin(&mut self, session: &Session, uv: Vec2, hit: Option<PenHit>) -> Result<(), CommandError> {
        // Enter / Finish asks for a new path where it was pressed: once another layer is selected
        // (another path to add to), a click goes to that one. It used to make a third layer, as
        // the flag was read before `edit` noticed the new selection.
        let moved = self.pending.is_empty() && self.domain.is_some_and(|d| d != session.selection());
        let force = self.new_on_click && hit.is_none() && !moved;
        if force && !self.pending.is_empty() { return Err(error("wait for the current path to finish drawing")); }
        if self.pending.len() >= 32 { return Err(error("wait for the queued pen points to finish drawing")); }
        let mut edit = self.edit(session, force)?;
        self.new_point = hit.is_none();
        if let Some(hit) = hit {
            if !edit.path.anchors.iter().any(|a| a.id == hit.anchor) { return Err(error("pen anchor no longer exists")); }
            if hit.handle == Handle::Anchor && self.is_selected(hit.anchor) && !self.extra.is_empty() {
                let others = self.selected_anchors().into_iter().filter(|&id| id != hit.anchor).collect();
                self.selected = Some(hit.anchor); self.extra = others;
            } else {
                self.set_selected(Some(hit.anchor));
            }
            edit.handle = Some(hit);
        } else {
            if edit.path.closed { return Err(error("open the path or choose New path before adding points")); }
            if edit.path.anchors.len() >= PenPath::MAX_ANCHORS { return Err(error("a path supports at most 256 anchors")); }
            let anchor = PenAnchor::new(uv); let id = anchor.id;
            edit.path.anchors.push(anchor); self.set_selected(Some(id));
            edit.handle = Some(PenHit { anchor: id, handle: Handle::Outgoing });
        }
        edit.path.validate().map_err(error)?;
        self.new_on_click = false; self.gesture = Some(edit); Ok(())
    }

    pub fn begin_surface(&mut self, session: &mut Session, camera: &crate::Camera, screen: Vec2, hit: Option<PenHit>) -> Result<(), CommandError> {
        let pick = session.pick(camera, screen).ok_or_else(|| error("click the model to place a pen point"))?;
        if pick.material_slot != session.selected_texture_set().material_slot {
            if hit.is_some() { return Err(error("edit this handle in the 2D view")); }
            let id = session.document().texture_set_for_slot(pick.material_slot).ok_or(CommandError::TextureSetNotFound)?.id;
            self.cancel(); session.execute(Command::SelectTextureSet(id))?;
            // A click on another texture set starts a path there.
            self.domain = Some(session.selection());
        }
        self.begin(session, surface_uv(session, &pick), hit)
    }

    pub fn drag_surface(&mut self, session: &Session, camera: &crate::Camera, screen: Vec2, separate: bool) {
        self.drag_surface_scaled(session, camera, screen, separate, false);
    }

    /// [`PenEditor::drag_surface`] with Painter's Ctrl on a handle: both tangents scale together.
    pub fn drag_surface_scaled(&mut self, session: &Session, camera: &crate::Camera, screen: Vec2, separate: bool, scale_both: bool) {
        if let Some(pick) = session.pick(camera, screen) && pick.material_slot == session.selected_texture_set().material_slot {
            self.drag_to_scaled(surface_uv(session, &pick), separate, scale_both);
        }
    }

    /// The point just added keeps no tangents however the pointer moves (Painter's Shift click:
    /// a straight segment to it).
    pub fn keep_new_point_straight(&mut self) {
        if let Some(edit) = self.gesture.as_mut() && edit.handle.is_some_and(|h| h.handle == Handle::Outgoing) && self.new_point {
            edit.handle = None;
        }
    }

    /// Dragging a handle: with `scale_both` the opposite tangent keeps its direction and takes
    /// the same change of length (Painter's Ctrl); otherwise as [`PenEditor::drag_to`].
    pub fn drag_to_scaled(&mut self, uv: Vec2, separate: bool, scale_both: bool) {
        if scale_both && uv.is_finite() && uv.abs().max_element() <= 4.0
            && let Some(edit) = self.gesture.as_mut()
            && let Some(hit) = edit.handle
            && hit.handle != Handle::Anchor
            && let Some(a) = edit.path.anchors.iter_mut().find(|a| a.id == hit.anchor)
        {
            let (dragged, other) = if hit.handle == Handle::Outgoing { (&mut a.outgoing, &mut a.incoming) } else { (&mut a.incoming, &mut a.outgoing) };
            let new = uv - a.position;
            let old = dragged.length();
            if old > 1e-9 { *other *= new.length() / old; }
            *dragged = new;
            return;
        }
        self.drag_to(uv, separate);
    }

    pub fn drag_to(&mut self, uv: Vec2, separate: bool) {
        if !uv.is_finite() || uv.abs().max_element() > 4.0 { return; }
        let group = self.extra.clone();
        let Some(edit) = self.gesture.as_mut() else { return; };
        let Some(hit) = edit.handle else { return; };
        if hit.handle == Handle::Anchor && !group.is_empty() {
            let Some(at) = edit.path.anchors.iter().find(|a| a.id == hit.anchor).map(|a| a.position) else { return; };
            let delta = uv - at;
            for a in edit.path.anchors.iter_mut().filter(|a| a.id == hit.anchor || group.contains(&a.id)) {
                a.position += delta;
            }
            return;
        }
        let Some(a) = edit.path.anchors.iter_mut().find(|a| a.id == hit.anchor) else { return; };
        match hit.handle {
            Handle::Anchor => a.position = uv,
            Handle::Incoming => { a.incoming = uv - a.position; if !separate { a.outgoing = -a.incoming; } }
            Handle::Outgoing => { a.outgoing = uv - a.position; if !separate { a.incoming = -a.outgoing; } }
        }
    }

    /// Called on release, including when the pointer has left the canvas.
    pub fn release(&mut self, session: &Session) -> Result<(), CommandError> {
        let Some(edit) = self.gesture.take() else { return Ok(()); };
        if self.pending.len() >= 32 { return Err(error("wait for the queued pen edits to finish drawing")); }
        if !edit.matches_selection(session) || !edit.scene_valid(session) { return Err(error("project changed; pen edit canceled")); }
        let expected = match &edit.layer.content { LayerContent::Paint(p) => p.path.as_ref(), _ => None };
        if !edit.new && expected == Some(&edit.path) { return Ok(()); }
        if self.pending.is_empty() && !edit.valid(session) { return Err(error("path changed; pen edit canceled")); }
        let scene = session.scene();
        let raster = PenRasterizer::new(&edit.path, edit.resolution).map_err(error)?.with_path_images(|id| session.resources().bitmap(id).cloned())
            .with_surface(&scene.mesh, &scene.bvh, session.selected_texture_set().material_slot).map_err(error)?;
        self.pending.push_back(Pending { edit, raster }); Ok(())
    }

    /// A path layer of the selected texture set with `path` drawn, not yet in the project.
    pub(crate) fn drawn_layer(&self, session: &Session, path: PenPath, name: &str) -> Result<Layer, CommandError> {
        if self.gesture.is_some() || !self.pending.is_empty() { return Err(error("wait for the current path to finish drawing")); }
        path.validate().map_err(error)?;
        let ts = session.selected_texture_set();
        let mut layer = Layer::new_paint(name, ts);
        layer.parts = session.selected_layer().and_then(|l| l.parts.clone());
        let scene = session.scene();
        let mut raster = PenRasterizer::new(&path, ts.resolution).map_err(error)?.with_path_images(|id| session.resources().bitmap(id).cloned())
            .with_surface(&scene.mesh, &scene.bvh, ts.material_slot).map_err(error)?;
        raster.run();
        let LayerContent::Paint(p) = &mut layer.content else { return Err(error("pen layer must be paint content")); };
        p.channels = raster.finish().ok_or_else(|| error("the path was not drawn"))?;
        p.path = Some(path);
        Ok(layer)
    }

    /// Add `path` as a new path layer named `name` above the selected layer, drawn at once.
    /// The selection stays where it was (a companion of the selected path, like needle holes).
    pub fn add_path_layer(&mut self, session: &mut Session, path: PenPath, name: &str) -> Result<(), CommandError> {
        let layer = self.drawn_layer(session, path, name)?;
        let before = session.selection().layer;
        session.execute(Command::InsertLayer { layer: Box::new(layer), label: format!("Add {name}") })?;
        session.execute(Command::SelectLayer(before))?;
        self.domain = Some(session.selection());
        Ok(())
    }

    /// [`PenEditor::set_path`] for a path restyled with another stitch or tile: the layer takes
    /// `name` too, in the same undo step, unless the user gave it a name of their own (it is
    /// renamed only while it still has a name this tool gives: a stitch, "Stitch tile" or "Pen path").
    pub fn restyle_path(&mut self, session: &Session, path: PenPath, name: &str) -> Result<(), CommandError> {
        self.set_path(session, path)?;
        if let Some(edit) = self.gesture.as_mut() {
            let current = edit.layer.name.as_str();
            let default = current == "Pen path" || current == "Stitch tile" || crate::stitch::find(current).is_some();
            if default && current != name { edit.rename = Some(name.to_string()); }
        }
        Ok(())
    }

    pub fn set_path(&mut self, session: &Session, path: PenPath) -> Result<(), CommandError> {
        path.validate().map_err(error)?;
        let mut edit = self.gesture.take().map(Ok).unwrap_or_else(|| self.edit(session, false))?;
        edit.path = path; edit.handle = None; edit.label = "Pen style";
        self.gesture = Some(edit); Ok(())
    }

    pub fn delete_anchor(&mut self, session: &Session) -> Result<(), CommandError> {
        let ids = self.selected_anchors();
        if ids.is_empty() { return Ok(()); }
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        path.anchors.retain(|a| !ids.contains(&a.id)); if path.anchors.len() < 2 { path.closed = false; }
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Delete pen point";
        self.set_selected(None); self.release(session)
    }

    /// Delete point `id` of the path on screen (Alt+click on it), as one undo step.
    pub fn delete_point(&mut self, session: &Session, id: AnchorId) -> Result<(), CommandError> {
        if !self.preview(session).is_some_and(|p| p.anchors.iter().any(|a| a.id == id)) { return Ok(()); }
        self.select_points(session, &[id], false);
        self.delete_anchor(session)
    }

    /// Mirror the path on screen across the symmetry plane of `axis` (0 = X, 1 = Y, 2 = Z) on the
    /// model (issue #796): every point and tangent handle moves to its mirror image on the
    /// surface, found in 3D, so it works whatever the UV layout (rotated or separate islands).
    /// The plane is the brush symmetry plane (the model's centre unless moved). One undo step.
    pub fn mirror_path(&mut self, session: &Session, axis: usize) -> Result<(), CommandError> {
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        if path.anchors.is_empty() || axis > 2 { return Ok(()); }
        let scene = session.scene();
        let (mesh, bvh) = (&scene.mesh, &scene.bvh);
        let slot = session.selected_texture_set().material_slot;
        let plane = session.brush.options.mirror_plane(axis, mesh.bounds.center());
        let reach = mesh.bounds.diagonal() * 0.05;
        let mirror_uv = |uv: Vec2| -> Option<Vec2> {
            let p = session.pen_uv_position(uv)?;
            let own = bvh.closest_point(p, reach, |t| mesh.tri_material[t as usize] == slot)?;
            let mut normal = mesh.interpolate(own.tri as usize, own.u, own.v).normal;
            normal[axis] = -normal[axis];
            let mut q = p;
            q[axis] = 2.0 * plane - q[axis];
            // The surface facing the mirrored way: not the back of a thin part near the image.
            let hit = bvh.closest_point(q, reach, |t| mesh.tri_material[t as usize] == slot && mesh.geometric_normal(t as usize).dot(normal) > 0.0)?;
            let (_, tile) = subcraft_mesh::uv_raster::wrap_to_tile(mesh.tri_uvs(hit.tri as usize));
            Some(mesh.interpolate(hit.tri as usize, hit.u, hit.v).uv - Vec2::new(tile[0] as f32, tile[1] as f32))
        };
        // A handle by a point along it that is on the model (the handle's tip may be off it).
        let mirror_handle = |anchor: Vec2, mirrored: Vec2, handle: Vec2| -> Vec2 {
            if handle.length_squared() < 1e-12 { return Vec2::ZERO; }
            [1.0f32, 0.5, 0.25, 0.1].iter().find_map(|&s| mirror_uv(anchor + handle * s).map(|m| (m - mirrored) / s)).unwrap_or(Vec2::ZERO)
        };
        let mut missed = 0;
        for a in &mut path.anchors {
            let Some(m) = mirror_uv(a.position) else { missed += 1; continue; };
            let (incoming, outgoing) = (mirror_handle(a.position, m, a.incoming), mirror_handle(a.position, m, a.outgoing));
            a.position = m; a.incoming = incoming; a.outgoing = outgoing;
        }
        if missed == path.anchors.len() { return Err(error("no point of this path has a mirror image on the model")); }
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Mirror pen path";
        self.release(session)?;
        if missed > 0 { return Err(error(&format!("{missed} point(s) have no mirror image on the model and stayed where they were"))); }
        Ok(())
    }

    /// Insert a point on segment `segment` at curve parameter `t` (a click on the curve), keeping
    /// the curve's shape; the new point is selected.
    pub fn insert_point(&mut self, session: &Session, segment: usize, t: f32) -> Result<(), CommandError> {
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        let id = path.split_segment(segment, t).ok_or_else(|| error("no room for another point on this path"))?;
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Insert pen point";
        self.set_selected(Some(id)); self.new_on_click = false;
        self.release(session)
    }

    /// Run the path the other way (Painter's Reverse path direction), as one undo step.
    pub fn reverse_path(&mut self, session: &Session) -> Result<(), CommandError> {
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        if path.anchors.len() < 2 { return Ok(()); }
        path.reverse();
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Reverse pen path";
        self.release(session)
    }

    /// Switch point `id` between corner and smooth (a double-click on it).
    pub fn toggle_point(&mut self, session: &Session, id: AnchorId) -> Result<(), CommandError> {
        let smooth = self.preview(session).ok_or_else(|| error("select a pen path"))?.is_smooth(id);
        self.set_selected(Some(id));
        self.shape_point(session, !smooth)
    }

    /// Whether a click on point `id` closes the path: it is the first point, the last point is
    /// the selected one, and the path is open with at least three points.
    pub fn closes_on(&self, session: &Session, id: AnchorId) -> bool {
        self.preview(session).is_some_and(|p| !p.is_closed() && p.anchors.len() >= 3 && p.anchors.first().is_some_and(|a| a.id == id) && self.selected == p.anchors.last().map(|a| a.id))
    }

    /// Close the path (a click on its first point while adding points).
    pub fn close_path(&mut self, session: &Session) -> Result<(), CommandError> {
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        path.closed = true;
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Close pen path";
        self.release(session)
    }

    pub fn shape_point(&mut self, session: &Session, smooth: bool) -> Result<(), CommandError> {
        let Some(id) = self.selected else { return Ok(()); };
        let mut path = self.preview(session).ok_or_else(|| error("select a pen path"))?.clone();
        let i = path.anchors.iter().position(|a| a.id == id).ok_or_else(|| error("select a pen point"))?;
        let p = path.anchors[i].position;
        let before = if i > 0 { path.anchors[i - 1].position } else if path.is_closed() { path.anchors.last().unwrap().position } else { p };
        let after = path.anchors.get(i + 1).map_or(if path.is_closed() { path.anchors[0].position } else { p }, |a| a.position);
        let tangent = if smooth { (after - before) / 6.0 } else { Vec2::ZERO };
        path.anchors[i].incoming = -tangent; path.anchors[i].outgoing = tangent;
        self.set_path(session, path)?; self.gesture.as_mut().unwrap().label = "Shape pen point";
        self.release(session)
    }

    /// Each frame performs bounded raster work. A pending edit never overwrites changes made
    /// by undo, another tool, project loading or texture-set/layer selection.
    pub fn poll(&mut self, session: &mut Session, budget: usize) -> Result<bool, CommandError> {
        let Some(mut pending) = self.pending.pop_front() else { return Ok(false); };
        if !pending.edit.valid(session) { self.cancel(); return Err(error("path changed; pending pen edit canceled")); }
        // The whole raster at once, in parallel: milliseconds, so a pen edit shows on release
        // (the old per-frame budget made edits trickle in over a second or more).
        let _ = budget;
        pending.raster.run();
        if !pending.raster.is_done() { self.pending.push_front(pending); return Ok(true); }
        let Edit { mut layer, path, new, label, selection, rename, .. } = pending.edit;
        let current = session.selection();
        if !new {
            layer = session.document().texture_set(selection.texture_set).and_then(|ts| ts.find(layer.id)).ok_or(CommandError::LayerNotFound)?.clone();
        }
        if let Some(name) = rename { layer.name = name; }
        let LayerContent::Paint(p) = &mut layer.content else { return Err(error("pen layer must be paint content")); };
        let mut images = pending.raster.finish().unwrap();
        // Reuse byte-identical tiles from the previous cache, keeping path history sparse.
        for (kind, image) in &mut images {
            if let Some(old) = p.channels.get(kind) && old.same_layout(image) {
                for i in 0..image.tile_count() {
                    if !image.tile_changed(old, i) { image.set_slot(i, old.tile(i).cloned()); }
                }
            }
        }
        p.path = Some(path); p.channels = images;
        let id = layer.id;
        if new {
            if current != selection {
                session.execute(Command::SelectTextureSet(selection.texture_set))?;
                session.execute(Command::SelectLayer(selection.layer))?;
            }
            session.execute(Command::InsertLayer { layer: Box::new(layer), label: label.into() })?;
            if current != selection {
                session.execute(Command::SelectTextureSet(current.texture_set))?;
                session.execute(Command::SelectLayer(current.layer))?;
                self.set_selected(None);
            }
        }
        else { session.execute(Command::ReplaceLayer { layer: id, replacement: Box::new(layer), label: label.into() })?; }
        if current != selection && current.layer != Some(id) { self.set_selected(None); }
        self.domain = Some(session.selection());
        Ok(!self.pending.is_empty())
    }
}

impl Edit {
    fn matches_selection(&self, session: &Session) -> bool {
        self.selection == session.selection() || (self.selection.texture_set == session.selection().texture_set && session.selection().layer == Some(self.layer.id))
    }
    fn scene_valid(&self, session: &Session) -> bool {
        std::sync::Arc::ptr_eq(&self.scene, &session.scene().mesh)
            && session.document().texture_set(self.selection.texture_set).is_some_and(|ts| ts.resolution == self.resolution)
    }
    fn valid(&self, session: &Session) -> bool {
        if !self.scene_valid(session) { return false; }
        let ts = session.document().texture_set(self.selection.texture_set).unwrap();
        if self.new { return self.selection.layer.is_none_or(|id| ts.find(id).is_some()); }
        let Some(layer) = ts.find(self.layer.id) else { return false; };
        match (&self.layer.content, &layer.content) {
            (LayerContent::Paint(before), LayerContent::Paint(now)) => before.path == now.path,
            _ => false,
        }
    }
}
