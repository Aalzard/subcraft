//! Project files (`.subcraft`): a zip container with a versioned logical schema.
//!
//! ```text
//! manifest.json        format name + schema version (read first, gates everything else)
//! mesh.bin             mesh::serialize blob
//! document.json        schema v1: texture sets, layer tree, masks, raster references
//! rasters/NNNNN.tiles  one sparse TiledImage per paint channel / mask base / mask paint effect
//! resources/<id>.<ext> original bytes of imported bitmaps referenced by fills
//! ```
//!
//! Saving is atomic: the container is written to a temporary file next to the target, synced,
//! then renamed over it, so a crash never leaves a half-written project.

pub mod fragment;
pub mod raster;
pub mod schema;

use std::collections::BTreeMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use subcraft_core::{EffectId, LayerId, ResourceId, TextureSetId};
use subcraft_doc::{
    ChannelBlend, ChannelDef, ContentEffect, ContentEffectKind, Document, FillChannel, FillContent, GroupContent, Layer,
    LayerContent, Mask, MaskEffect,
    MaskEffectKind, PaintContent, PartMask, Projection, Resource, ResourceStore, TextureSet,
};
use subcraft_image::TiledImage;
use subcraft_mesh::Mesh;
use zip::write::SimpleFileOptions;

use schema::*;

pub const EXTENSION: &str = "subcraft";

/// Largest single (uncompressed) entry read from a project / fragment container.
pub const MAX_ENTRY_BYTES: u64 = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a valid project container: {0}")]
    Container(String),
    #[error("not a SubCraft project")]
    NotAProject,
    #[error("project was saved by a newer SubCraft (schema {0}, this version reads up to {SCHEMA_VERSION})")]
    UnsupportedVersion(u32),
    #[error("project data is invalid: {0}")]
    Invalid(String),
    #[error("not saved: {0} would be {1} MB, more than the {max} MB a project can hold and still open", max = MAX_ENTRY_BYTES >> 20)]
    TooLarge(String, u64),
}

/// Saving refuses an entry the loader would reject (`MAX_ENTRY_BYTES`), so a save never writes a
/// project that then can't be opened. The previous file on disk stays as it was.
fn check_entry_size(name: &str, len: usize) -> Result<(), ProjectError> {
    if len as u64 > MAX_ENTRY_BYTES {
        return Err(ProjectError::TooLarge(name.to_string(), (len as u64) >> 20));
    }
    Ok(())
}

impl From<zip::result::ZipError> for ProjectError {
    fn from(e: zip::result::ZipError) -> Self {
        ProjectError::Container(e.to_string())
    }
}

/// Baked mesh maps per texture set.
pub type MeshMapSet = BTreeMap<TextureSetId, BTreeMap<subcraft_core::MeshMapKind, TiledImage>>;

/// Everything a project file holds.
#[derive(Debug)]
pub struct ProjectData {
    pub mesh: Mesh,
    pub document: Document,
    /// Saved with the project, outside the undo history.
    pub settings: subcraft_doc::ProjectSettings,
    pub resources: ResourceStore,
    pub mesh_maps: MeshMapSet,
}

// ----- save ----------------------------------------------------------------------------------

struct Writer {
    /// Shared (copy-on-write) handles; encoded and compressed together in [`write_payload`].
    rasters: Vec<(String, TiledImage)>,
}

impl Writer {
    fn raster(&mut self, img: &TiledImage) -> String {
        let name = format!("rasters/{:05}.tiles", self.rasters.len());
        self.rasters.push((name.clone(), img.clone()));
        name
    }

    fn mask_effect(&mut self, e: &MaskEffect) -> MaskEffectV1 {
        MaskEffectV1 {
            id: e.id.0,
            name: e.name.clone(),
            visible: e.visible,
            blend: e.blend,
            opacity: e.opacity,
            kind: match &e.kind {
                MaskEffectKind::Paint { image } => MaskEffectKindV1::Paint { raster: self.raster(image) },
                MaskEffectKind::Fill { value, procedural, projection } => {
                    MaskEffectKindV1::Fill { value: *value, procedural: *procedural, projection: *projection }
                }
                MaskEffectKind::Generator(g) => MaskEffectKindV1::Generator { generator: *g },
                MaskEffectKind::Levels(l) => MaskEffectKindV1::Levels { levels: *l },
                MaskEffectKind::Filter(filter) => MaskEffectKindV1::Filter { filter: *filter },
                MaskEffectKind::Invert => MaskEffectKindV1::Invert,
                MaskEffectKind::Image { resource, projection, invert, balance, contrast } => {
                    MaskEffectKindV1::Image { resource: resource.0, projection: *projection, invert: *invert, balance: *balance, contrast: *contrast }
                }
                MaskEffectKind::IdColor(id) => MaskEffectKindV1::IdColor { id_color: id.clone() },
                MaskEffectKind::Anchor => MaskEffectKindV1::Anchor,
                MaskEffectKind::AnchorRef { input, levels } => MaskEffectKindV1::AnchorRef { input: *input, levels: *levels },
                MaskEffectKind::Compare(c) => MaskEffectKindV1::Compare { compare: *c },
            },
            graph: e.graph.as_deref().filter(|_| matches!(e.kind, MaskEffectKind::Image { .. })).map(schema::GraphV19::from_doc),
        }
    }

    fn paint_channels(&mut self, channels: &BTreeMap<subcraft_core::ChannelKind, TiledImage>) -> Vec<PaintChannelV1> {
        channels.iter().map(|(&channel, img)| PaintChannelV1 { channel, raster: self.raster(img) }).collect()
    }

    fn content_effect(&mut self, e: &ContentEffect) -> ContentEffectV5 {
        ContentEffectV5 {
            id: e.id.0,
            name: e.name.clone(),
            visible: e.visible,
            blend: blends(&e.blend),
            kind: match &e.kind {
                ContentEffectKind::Paint { channels } => ContentEffectKindV5::Paint { channels: self.paint_channels(channels) },
                ContentEffectKind::Fill(f) => ContentEffectKindV5::Fill { projection: f.projection, channels: fill_channels(f) },
                ContentEffectKind::Levels { channel, levels } => ContentEffectKindV5::Levels { channel: *channel, levels: *levels },
                ContentEffectKind::Filter { channel, filter } => ContentEffectKindV5::Filter { channel: *channel, filter: *filter },
                ContentEffectKind::Anchor => ContentEffectKindV5::Anchor,
                ContentEffectKind::Generator(g) => ContentEffectKindV5::Generator { generator: *g },
                ContentEffectKind::Material(m) => ContentEffectKindV5::Material { filter: *m },
            },
            extra_channels: e.extra_channels.iter().copied().collect(),
            graph: e.graph.as_deref().filter(|_| matches!(e.kind, ContentEffectKind::Fill(_))).map(schema::GraphV19::from_doc),
        }
    }

    fn layer(&mut self, l: &Layer) -> LayerV1 {
        let blend = blends(&l.blend);
        let mask = l.mask.as_ref().map(|m| MaskV1 {
            enabled: m.enabled,
            base: self.raster(&m.base),
            effects: m.effects.iter().map(|e| self.mask_effect(e)).collect(),
        });
        let content = match &l.content {
            LayerContent::Paint(p) => ContentV1::Paint {
                channels: self.paint_channels(&p.channels),
                path: p.path.as_ref().map(|path| PenPathV4 {
                    anchors: path.anchors.iter().map(|a| PenAnchorV4 { id: a.id.0, position: a.position.to_array(), incoming: a.incoming.to_array(), outgoing: a.outgoing.to_array() }).collect(),
                    closed: path.closed, radius: path.radius, hardness: path.hardness, opacity: path.opacity,
                    values: path.values.iter().map(|(&channel, value)| PenChannelV4 { channel, value: value.0 }).collect(),
                    kind: path.kind,
                    stamp: path.stamp,
                    ribbon: path.ribbon,
                }),
                text: p.text.as_ref().map(|t| TextLayerV16 {
                    text: t.style.text.clone(), font: t.font.clone(), letter_spacing: t.style.letter_spacing, line_spacing: t.style.line_spacing,
                    align: t.style.align, direction: t.style.direction, center: t.center.to_array(), size: t.size, rotation: t.rotation, opacity: t.opacity,
                    values: t.values.iter().map(|(&channel, value)| PenChannelV4 { channel, value: value.0 }).collect(),
                }),
                alpha_lock: p.alpha_lock,
            },
            LayerContent::Fill(f) => ContentV1::Fill { projection: f.projection, channels: fill_channels(f) },
            LayerContent::Group(g) => ContentV1::Folder { expanded: g.expanded, children: g.children.iter().map(|c| self.layer(c)).collect() },
        };
        let parts = l.parts.as_ref().map(|p| PartsV1 { enabled: p.enabled, kind: p.kind, parts: p.parts.iter().copied().collect() });
        let content_effects = l.content_effects.iter().map(|e| self.content_effect(e)).collect();
        LayerV1 { id: l.id.0, name: l.name.clone(), visible: l.visible, blend, mask, parts, color: l.color, instance_of: l.instance_of.map(|i| i.0), content, content_effects, material: l.material.as_deref().map(schema::MaterialV1::from_doc), graph: l.graph.as_deref().map(schema::GraphV19::from_doc) }
    }
}

fn blends(blend: &BTreeMap<subcraft_core::ChannelKind, ChannelBlend>) -> Vec<BlendV1> {
    blend.iter().map(|(&channel, b)| BlendV1 { channel, mode: b.mode, opacity: b.opacity }).collect()
}

fn fill_channels(f: &FillContent) -> Vec<FillChannelV1> {
    f.channels.iter().map(|(&channel, c)| FillChannelV1 { channel, enabled: c.enabled, source: c.source.clone(), strength: c.strength, adjust: c.adjust }).collect()
}

fn read_fill(projection: Projection, channels: &[FillChannelV1]) -> FillContent {
    FillContent {
        projection,
        channels: channels.iter().map(|c| (c.channel, FillChannel { enabled: c.enabled, source: c.source.clone(), strength: c.strength, adjust: c.adjust })).collect(),
    }
}

fn referenced_resources(doc: &Document, settings: &subcraft_doc::ProjectSettings) -> Vec<ResourceId> {
    let mut out = Vec::new();
    for ts in &doc.texture_sets {
        for l in &ts.layers {
            l.collect_resources(&mut out);
        }
    }
    // The colour profile's LUT travels with the project's display settings.
    if let Some(lut) = settings.display.as_ref().and_then(|d| d.color_lut) && !out.contains(&lut) {
        out.push(lut);
    }
    out
}

/// Write a project container to any seekable writer (files, memory buffers in tests).
pub fn write_project<W: Write + Seek>(
    w: W,
    mesh: &Mesh,
    doc: &Document,
    resources: &ResourceStore,
    mesh_maps: &MeshMapSet,
) -> Result<W, ProjectError> {
    write_project_with(w, mesh, doc, resources, mesh_maps, &subcraft_doc::ProjectSettings::default())
}

/// Like [`write_project`], with the project settings.
pub fn write_project_with<W: Write + Seek>(
    w: W,
    mesh: &Mesh,
    doc: &Document,
    resources: &ResourceStore,
    mesh_maps: &MeshMapSet,
    settings: &subcraft_doc::ProjectSettings,
) -> Result<W, ProjectError> {
    let mut writer = Writer { rasters: Vec::new() };
    let texture_sets = doc
        .texture_sets
        .iter()
        .map(|ts| TextureSetV1 {
            id: ts.id.0,
            name: ts.name.clone(),
            description: ts.description.clone(),
            material_slot: ts.material_slot,
            resolution: ts.resolution,
            mixing: ts.mixing,
            albedo_filter: ts.albedo_filter,
            udim_tile: ts.udim_tile,
            paint_across_udims: ts.paint_across_udims,
            transparent: ts.transparent,
            alpha: ts.alpha,
            channels: ts.channels.iter().map(|c| ChannelDefV1 { kind: c.kind, format: c.format }).collect(),
            user_channel_names: ts.user_channel_names.clone(),
            layers: ts.layers.iter().map(|l| writer.layer(l)).collect(),
            mesh_maps: mesh_maps
                .get(&ts.id)
                .map(|m| m.iter().map(|(&kind, img)| MeshMapV1 { kind, raster: writer.raster(img) }).collect())
                .unwrap_or_default(),
            id_color_edits: ts.id_color_edits.iter().map(|e| crate::schema::IdColorEditV1 { map: e.map, from: e.from, to: e.to }).collect(),
        })
        .collect();
    let (res_entries, res_files) = pack_resources(&referenced_resources(doc, settings), resources);
    let document = DocumentV1 { texture_sets, resources: res_entries, settings: settings.clone() };
    let manifest = Manifest {
        format: FORMAT_NAME.into(),
        schema_version: SCHEMA_VERSION,
        writer: format!("SubCraft {}", env!("CARGO_PKG_VERSION")),
        mesh: "mesh.bin".into(),
        document: "document.json".into(),
    };

    let document = to_json(&document);
    let mesh_bin = subcraft_mesh::serialize::encode(mesh);
    check_entry_size("document.json", document.len())?;
    check_entry_size("mesh.bin", mesh_bin.len())?;
    for (name, bytes) in &res_files {
        check_entry_size(name, bytes.len())?;
    }

    let mut zip = zip::ZipWriter::new(w);
    let deflate = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("manifest.json", deflate)?;
    zip.write_all(to_json(&manifest).as_bytes())?;
    zip.start_file("document.json", deflate)?;
    zip.write_all(document.as_bytes())?;
    zip.start_file("mesh.bin", deflate)?;
    zip.write_all(&mesh_bin)?;
    write_payload(&mut zip, &writer.rasters, &res_files)?;
    Ok(zip.finish()?)
}

/// Resource table entries + file payloads for `ids`. A resource that only exists as pixels (the
/// Painter importer's solved textures and embedded images have no original file) is encoded
/// losslessly; skipping it would leave the layers that use it pointing at nothing after a reload.
fn pack_resources(ids: &[ResourceId], resources: &ResourceStore) -> (Vec<ResourceV1>, Vec<(String, Arc<Vec<u8>>)>) {
    let mut files = Vec::new();
    let mut entries = Vec::new();
    for &id in ids {
        let Some(r) = resources.get(id) else { continue };
        let (bytes, ext) = match &r.encoded {
            Some(bytes) => {
                // By content, so re-saving a loaded project keeps the extension (TGA falls back to the name).
                let hint = r.source_path.as_deref().and_then(|p| p.to_str()).unwrap_or(&r.name);
                let ext = match r.kind {
                    subcraft_doc::ResourceKind::Font => font_extension(bytes).to_string(),
                    subcraft_doc::ResourceKind::GraphPackage => package_extension(&r.name),
                    _ => subcraft_image::guess_extension(bytes, Some(hint)),
                };
                (bytes.clone(), ext)
            }
            None => match subcraft_image::encode_bitmap(&r.bitmap) {
                Ok((bytes, ext)) => (Arc::new(bytes), ext.to_string()),
                Err(e) => {
                    log::warn!("resource {} has no original file bytes and could not be encoded ({e}); not saved", r.name);
                    continue;
                }
            },
        };
        let file = format!("resources/{}.{ext}", id.0);
        entries.push(ResourceV1 { id: id.0, name: r.name.clone(), kind: r.kind, file: file.clone() });
        files.push((file, bytes.clone()));
    }
    (entries, files)
}

/// Raster blobs (deflated) and resource files (stored: already compressed image formats).
///
/// Rasters are encoded and deflated on all cores, each into its own one-entry archive, and the
/// finished entries are then merged in order: the file is the same as writing them one by one.
fn write_payload<W: Write + Seek>(
    zip: &mut zip::ZipWriter<W>,
    rasters: &[(String, TiledImage)],
    resources: &[(String, Arc<Vec<u8>>)],
) -> Result<(), ProjectError> {
    let deflate = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: Vec<std::sync::OnceLock<Result<Vec<u8>, ProjectError>>> = rasters.iter().map(|_| std::sync::OnceLock::new()).collect();
    let compress = |(name, img): &(String, TiledImage)| -> Result<Vec<u8>, ProjectError> {
        let mut one = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        one.start_file(name.as_str(), deflate)?;
        one.write_all(&raster::encode(img))?;
        Ok(one.finish()?.into_inner())
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(rasters.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(r) = rasters.get(i) else { break };
                    let _ = done[i].set(compress(r));
                }
            });
        }
    });
    for slot in done {
        let bytes = slot.into_inner().expect("every raster was compressed")?;
        zip.merge_archive(zip::ZipArchive::new(std::io::Cursor::new(bytes))?)?;
    }
    for (name, bytes) in resources {
        zip.start_file(name.as_str(), SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored))?;
        zip.write_all(bytes)?;
    }
    Ok(())
}

/// A graph package keeps its original extension (`sbsar`, `mcmat`, ...); anything odd is `bin`.
fn package_extension(name: &str) -> String {
    let ext = std::path::Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    if !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphanumeric()) { ext } else { "bin".into() }
}

fn font_extension(bytes: &[u8]) -> &'static str {
    match bytes.get(..4) {
        Some(b"OTTO") => "otf",
        Some(b"ttcf") => "ttc",
        _ => "ttf",
    }
}

fn unpack_resources<R: Read + Seek>(loader: &mut Loader<'_, R>, entries: &[ResourceV1]) -> Result<ResourceStore, ProjectError> {
    let mut resources = ResourceStore::default();
    for r in entries {
        let bytes = loader.bytes(&r.file)?;
        let bitmap = if r.kind == subcraft_doc::ResourceKind::Font {
            subcraft_text::Font::from_bytes(Arc::new(bytes.clone()), 0).map_err(|e| ProjectError::Invalid(format!("font {}: {e}", r.name)))?;
            subcraft_image::Bitmap::new_f32(1, 1, 1, vec![0.0])
        } else if r.kind == subcraft_doc::ResourceKind::GraphPackage {
            // Opened by its engine when a layer needs it; a broken package only breaks that
            // layer's controls, never the project.
            subcraft_image::Bitmap::new_f32(1, 1, 1, vec![0.0])
        } else {
            subcraft_image::io::decode_bitmap(&bytes, Some(&r.file)).map_err(|e| ProjectError::Invalid(format!("resource {}: {e}", r.name)))?
        };
        resources.insert(Resource {
            id: ResourceId(r.id),
            name: r.name.clone(),
            kind: r.kind,
            bitmap: Arc::new(bitmap),
            source_path: None,
            encoded: Some(Arc::new(bytes)),
        });
    }
    Ok(resources)
}

fn to_json<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string_pretty(v).expect("schema types serialize")
}

/// Save atomically to `path` (temp file + rename).
pub fn save_project(path: &Path, mesh: &Mesh, doc: &Document, resources: &ResourceStore, mesh_maps: &MeshMapSet) -> Result<(), ProjectError> {
    save_project_with(path, mesh, doc, resources, mesh_maps, &subcraft_doc::ProjectSettings::default())
}

/// Like [`save_project`], with the project settings.
pub fn save_project_with(path: &Path, mesh: &Mesh, doc: &Document, resources: &ResourceStore, mesh_maps: &MeshMapSet, settings: &subcraft_doc::ProjectSettings) -> Result<(), ProjectError> {
    let settings = &settings_for_file(settings, path);
    let tmp = temp_path(path);
    let result = (|| -> Result<(), ProjectError> {
        let file = std::fs::File::create(&tmp)?;
        let buf = write_project_with(std::io::BufWriter::new(file), mesh, doc, resources, mesh_maps, settings)?;
        let file = buf.into_inner().map_err(|e| ProjectError::Io(e.into_error()))?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Whether `p` is an absolute path on any platform (`/x`, `\\server`, `C:\x`, `C:/x`), so a
/// project saved on one system doesn't read another system's absolute path as relative.
fn looks_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/') || p.starts_with('\\') || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'))
}

/// An export folder as written in the project file at `project`: relative to the project file's
/// folder (with `/`) when it is inside it, else unchanged.
pub fn folder_for_file(folder: &str, project: &Path) -> String {
    let Some(dir) = project.parent().filter(|d| !d.as_os_str().is_empty()) else { return folder.to_string() };
    match Path::new(folder).strip_prefix(dir) {
        Ok(rel) if Path::new(folder).is_absolute() => {
            let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            if parts.is_empty() { ".".to_string() } else { parts.join("/") }
        }
        _ => folder.to_string(),
    }
}

/// An export folder read from the project file at `project`: a relative one is under the project
/// file's folder.
pub fn folder_from_file(stored: &str, project: &Path) -> String {
    if looks_absolute(stored) {
        return stored.to_string();
    }
    let dir = project.parent().unwrap_or(Path::new(""));
    let mut out = dir.to_path_buf();
    for part in stored.split(['/', '\\']).filter(|p| !p.is_empty() && *p != ".") {
        out.push(part);
    }
    out.display().to_string()
}

/// The settings as written in the project file at `path` (export folders made relative).
fn settings_for_file(settings: &subcraft_doc::ProjectSettings, path: &Path) -> subcraft_doc::ProjectSettings {
    let mut s = settings.clone();
    s.export_folder = s.export_folder.map(|f| folder_for_file(&f, path));
    if let Some(c) = &mut s.export {
        c.folder = c.folder.take().map(|f| folder_for_file(&f, path));
    }
    s
}

/// The settings read from the project file at `path` (export folders made absolute).
fn settings_from_file(mut data: ProjectData, path: &Path) -> ProjectData {
    let s = &mut data.settings;
    s.export_folder = s.export_folder.take().map(|f| folder_from_file(&f, path));
    if let Some(c) = &mut s.export {
        c.folder = c.folder.take().map(|f| folder_from_file(&f, path));
    }
    data
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".saving");
    path.with_file_name(name)
}

// ----- load ----------------------------------------------------------------------------------

struct Loader<'a, R: Read + Seek> {
    zip: &'a mut zip::ZipArchive<R>,
    cache: BTreeMap<String, TiledImage>,
    /// Rasters already inflated and decoded (see [`decode_rasters`]); the rest is read on demand.
    decoded: BTreeMap<String, TiledImage>,
    /// Skip the range checks of filter parameters: for files this program wrote itself that
    /// hold what an importer produced (the import cache), which must come back unchanged.
    trusted: bool,
}

impl<R: Read + Seek> Loader<'_, R> {
    fn bytes(&mut self, name: &str) -> Result<Vec<u8>, ProjectError> {
        let f = self.zip.by_name(name).map_err(|_| ProjectError::Invalid(format!("missing entry {name}")))?;
        // The declared size is attacker-controlled in a downloaded file: cap the allocation and
        // the bytes actually inflated.
        if f.size() > MAX_ENTRY_BYTES {
            return Err(ProjectError::Invalid(format!("{name}: {} MB is larger than the {} MB entry limit", f.size() >> 20, MAX_ENTRY_BYTES >> 20)));
        }
        let mut v = Vec::with_capacity(f.size() as usize);
        f.take(MAX_ENTRY_BYTES + 1).read_to_end(&mut v)?;
        if v.len() as u64 > MAX_ENTRY_BYTES {
            return Err(ProjectError::Invalid(format!("{name}: larger than the {} MB entry limit", MAX_ENTRY_BYTES >> 20)));
        }
        Ok(v)
    }

    /// The raster entry `name`, decoded.
    fn decode(&mut self, name: &str) -> Result<TiledImage, ProjectError> {
        if let Some(img) = self.decoded.remove(name) {
            return Ok(img);
        }
        raster::decode(&self.bytes(name)?).map_err(|e| ProjectError::Invalid(format!("{name}: {e}")))
    }

    fn raster(&mut self, name: &str, resolution: u32) -> Result<TiledImage, ProjectError> {
        if let Some(img) = self.cache.get(name) {
            return Ok(img.clone());
        }
        let img = self.decode(name)?;
        if img.width() != resolution || img.height() != resolution {
            return Err(ProjectError::Invalid(format!("{name}: {}x{} does not match resolution {resolution}", img.width(), img.height())));
        }
        self.cache.insert(name.to_string(), img.clone());
        Ok(img)
    }

    /// Settings a generator computes with must be in range: a NaN point or an infinite radius
    /// (1e39 reads as infinity) loaded and made the whole mask or channel NaN.
    fn check_generator(generator: &subcraft_doc::Generator, trusted: bool) -> Result<(), ProjectError> {
        if trusted {
            return Ok(());
        }
        if generator.editor.as_ref().is_some_and(|e| !e.valid()) {
            return Err(ProjectError::Invalid("invalid Mask Editor settings".into()));
        }
        if generator.fiber.as_ref().is_some_and(|f| !f.valid()) {
            return Err(ProjectError::Invalid("invalid Fiber Glass Edge Wear settings".into()));
        }
        if generator.drip.as_ref().is_some_and(|d| !d.valid()) {
            return Err(ProjectError::Invalid("invalid Dripping Rust settings".into()));
        }
        if generator.builder.as_ref().is_some_and(|b| !b.valid()) {
            return Err(ProjectError::Invalid("invalid Mask Builder settings".into()));
        }
        if generator.shape.as_ref().is_some_and(|s| !s.valid()) {
            return Err(ProjectError::Invalid("invalid generator shape settings".into()));
        }
        Ok(())
    }

    /// The symmetry and cylinder angle of a fill projection were never checked on load: a NaN
    /// or infinite value made every texel of the fill NaN, a huge radial count stalled it.
    fn check_projection(&self, p: &Projection) -> Result<(), ProjectError> {
        if !self.trusted && !p.valid() {
            return Err(ProjectError::Invalid("invalid fill projection".into()));
        }
        Ok(())
    }

    fn mask_effect(&mut self, e: &MaskEffectV1, res: u32) -> Result<MaskEffect, ProjectError> {
        let kind = match &e.kind {
            MaskEffectKindV1::Paint { raster } => MaskEffectKind::Paint { image: self.raster(raster, res)? },
            MaskEffectKindV1::Fill { value, procedural, projection } => {
                self.check_projection(projection)?;
                MaskEffectKind::Fill { value: *value, procedural: *procedural, projection: *projection }
            }
            MaskEffectKindV1::Generator { generator } => {
                // A Mask Editor value out of range (a huge contrast reads as infinity) made the mask NaN.
                Self::check_generator(generator, self.trusted)?;
                MaskEffectKind::Generator(*generator)
            }
            MaskEffectKindV1::Levels { levels } => {
                if !self.trusted && !levels.valid() { return Err(ProjectError::Invalid("invalid levels".into())); }
                MaskEffectKind::Levels(*levels)
            }
            MaskEffectKindV1::Filter { filter } => {
                if !self.trusted && (!filter.valid() || !filter.supports_mask()) { return Err(ProjectError::Invalid("invalid mask filter".into())); }
                MaskEffectKind::Filter(*filter)
            }
            MaskEffectKindV1::Invert => MaskEffectKind::Invert,
            MaskEffectKindV1::Image { resource, projection, invert, balance, contrast } => {
                self.check_projection(projection)?;
                if !(0.0..=1.0).contains(balance) || !(0.0..=1.0).contains(contrast) { return Err(ProjectError::Invalid("invalid image mask balance / contrast".into())); }
                MaskEffectKind::Image { resource: ResourceId(*resource), projection: *projection, invert: *invert, balance: *balance, contrast: *contrast }
            }
            MaskEffectKindV1::IdColor { id_color } => {
                if !id_color.valid() { return Err(ProjectError::Invalid("invalid ID color mask".into())); }
                MaskEffectKind::IdColor(id_color.clone())
            }
            MaskEffectKindV1::Anchor => MaskEffectKind::Anchor,
            MaskEffectKindV1::AnchorRef { input, levels } => {
                if !self.trusted && levels.as_ref().is_some_and(|l| !l.valid()) { return Err(ProjectError::Invalid("invalid levels".into())); }
                MaskEffectKind::AnchorRef { input: *input, levels: *levels }
            }
            MaskEffectKindV1::Compare { compare } => {
                if !compare.valid() { return Err(ProjectError::Invalid("invalid compare mask".into())); }
                MaskEffectKind::Compare(*compare)
            }
        };
        let graph = e.graph.as_ref().filter(|_| matches!(kind, MaskEffectKind::Image { .. })).map(|g| Arc::new(g.to_doc()));
        Ok(MaskEffect { id: EffectId(e.id), name: e.name.clone(), visible: e.visible, blend: e.blend, opacity: e.opacity, kind, graph })
    }

    fn paint_channels(&mut self, channels: &[PaintChannelV1], res: u32) -> Result<BTreeMap<subcraft_core::ChannelKind, TiledImage>, ProjectError> {
        let mut out = BTreeMap::new();
        for c in channels {
            let img = self.raster(&c.raster, res)?;
            if img.comps() != c.channel.components() + 1 {
                return Err(ProjectError::Invalid(format!("{}: wrong component count for {:?}", c.raster, c.channel)));
            }
            out.insert(c.channel, img);
        }
        Ok(out)
    }

    fn content_effect(&mut self, e: &ContentEffectV5, res: u32) -> Result<ContentEffect, ProjectError> {
        let kind = match &e.kind {
            ContentEffectKindV5::Paint { channels } => ContentEffectKind::Paint { channels: self.paint_channels(channels, res)? },
            ContentEffectKindV5::Fill { projection, channels } => {
                self.check_projection(projection)?;
                ContentEffectKind::Fill(read_fill(*projection, channels))
            }
            ContentEffectKindV5::Filter { channel, filter } => {
                if !self.trusted && (!filter.valid() || !filter.supports_channel(*channel)) { return Err(ProjectError::Invalid("invalid content filter".into())); }
                ContentEffectKind::Filter { channel: *channel, filter: *filter }
            }
            ContentEffectKindV5::Levels { channel, levels } => {
                if *channel == subcraft_core::ChannelKind::Normal {
                    return Err(ProjectError::Invalid("levels effect on the normal channel".into()));
                }
                // Checked like mask Levels: an infinite handle made every texel of the channel NaN.
                if !self.trusted && !levels.valid() { return Err(ProjectError::Invalid("invalid levels".into())); }
                ContentEffectKind::Levels { channel: *channel, levels: *levels }
            }
            ContentEffectKindV5::Anchor => ContentEffectKind::Anchor,
            ContentEffectKindV5::Generator { generator } => {
                Self::check_generator(generator, self.trusted)?;
                ContentEffectKind::Generator(*generator)
            }
            ContentEffectKindV5::Material { filter } => {
                if !self.trusted && !filter.valid() { return Err(ProjectError::Invalid("invalid material filter".into())); }
                ContentEffectKind::Material(*filter)
            }
        };
        let blend = e.blend.iter().map(|b| (b.channel, ChannelBlend { mode: b.mode, opacity: b.opacity })).collect();
        let extra_channels = if matches!(kind, ContentEffectKind::Filter { .. }) { e.extra_channels.iter().copied().collect() } else { Default::default() };
        let graph = e.graph.as_ref().filter(|_| matches!(kind, ContentEffectKind::Fill(_))).map(|g| Arc::new(g.to_doc()));
        Ok(ContentEffect { id: EffectId(e.id), name: e.name.clone(), visible: e.visible, blend, kind, extra_channels, graph })
    }

    fn layer(&mut self, l: &LayerV1, res: u32) -> Result<Layer, ProjectError> {
        let mask = match &l.mask {
            None => None,
            Some(m) => {
                let base = self.raster(&m.base, res)?;
                if base.comps() != 1 {
                    return Err(ProjectError::Invalid("mask base must have 1 component".into()));
                }
                let mut effects = Vec::new();
                for e in &m.effects {
                    effects.push(Arc::new(self.mask_effect(e, res)?));
                }
                Some(Mask { enabled: m.enabled, base, effects })
            }
        };
        let content = match &l.content {
            ContentV1::Paint { channels, path, text, alpha_lock } => {
                let mut p = PaintContent { alpha_lock: *alpha_lock, ..PaintContent::default() };
                if let Some(t) = text {
                    if path.is_some() { return Err(ProjectError::Invalid("a layer cannot be both a pen path and text".into())); }
                    let decal = subcraft_doc::TextDecal {
                        style: subcraft_text::TextStyle { text: t.text.clone(), letter_spacing: t.letter_spacing, line_spacing: t.line_spacing, align: t.align, direction: t.direction },
                        font: t.font.clone(), center: t.center.into(), size: t.size, rotation: t.rotation, opacity: t.opacity,
                        values: t.values.iter().map(|v| (v.channel, subcraft_core::ChannelValue(v.value))).collect(),
                    };
                    decal.validate().map_err(|e| ProjectError::Invalid(e.into()))?;
                    if decal.values.len() != t.values.len() { return Err(ProjectError::Invalid("duplicate text channels".into())); }
                    p.text = Some(decal);
                }
                if let Some(path) = path {
                    let source = subcraft_doc::PenPath {
                        anchors: path.anchors.iter().map(|a| subcraft_doc::PenAnchor { id: subcraft_core::AnchorId(a.id), position: a.position.into(), incoming: a.incoming.into(), outgoing: a.outgoing.into() }).collect(),
                        closed: path.closed, radius: path.radius, hardness: path.hardness, opacity: path.opacity,
                        values: path.values.iter().map(|v| (v.channel, subcraft_core::ChannelValue(v.value))).collect(),
                        kind: path.kind,
                        stamp: path.stamp,
                        ribbon: path.ribbon,
                    };
                    source.validate().map_err(|e| ProjectError::Invalid(e.into()))?;
                    if source.values.len() != path.values.len() { return Err(ProjectError::Invalid("duplicate pen channels".into())); }
                    p.path = Some(source);
                }
                p.channels = self.paint_channels(channels, res)?;
                LayerContent::Paint(p)
            }
            ContentV1::Fill { projection, channels } => {
                self.check_projection(projection)?;
                LayerContent::Fill(read_fill(*projection, channels))
            }
            ContentV1::Folder { expanded, children } => LayerContent::Group(GroupContent {
                expanded: *expanded,
                children: children.iter().map(|c| self.layer(c, res).map(Arc::new)).collect::<Result<_, _>>()?,
            }),
        };
        if matches!(content, LayerContent::Group(_)) && l.content_effects.iter().any(|e|
            !matches!(e.kind, ContentEffectKindV5::Filter { .. } | ContentEffectKindV5::Levels { .. } | ContentEffectKindV5::Anchor | ContentEffectKindV5::Material { .. })) {
            return Err(ProjectError::Invalid("source effects on a folder".into()));
        }
        let content_effects = l.content_effects.iter().map(|e| self.content_effect(e, res).map(Arc::new)).collect::<Result<_, _>>()?;
        Ok(Layer {
            id: LayerId(l.id),
            name: l.name.clone(),
            visible: l.visible,
            blend: l.blend.iter().map(|b| (b.channel, ChannelBlend { mode: b.mode, opacity: b.opacity })).collect(),
            mask,
            parts: l.parts.as_ref().map(|p| PartMask { enabled: p.enabled, kind: p.kind, parts: p.parts.iter().copied().collect() }),
            color: l.color,
            instance_of: l.instance_of.map(LayerId),
            content,
            content_effects,
            material: l.material.as_ref().map(|m| Arc::new(m.to_doc())),
            graph: l.graph.as_ref().map(|g| Arc::new(g.to_doc())),
        })
    }
}

/// Read a project container.
pub fn read_project<R: Read + Seek>(r: R) -> Result<ProjectData, ProjectError> {
    read_project_checked(r, false, BTreeMap::new())
}

/// Rasters above this declared size are left to the sequential reader (bounds what the parallel
/// pass can hold at once on a file that lies about its sizes).
const PARALLEL_RASTER_BYTES: u64 = 256 << 20;

/// Inflate and decode the raster entries of the project at `path` on all cores, each thread with
/// its own handle on the file. Inflating was most of the load time and ran one entry at a time.
///
/// Purely an accelerator: an entry that cannot be read or decoded here (or is very large) is
/// simply left out, and the loader then reads it itself and reports exactly the error it always
/// did. Decoding is deterministic, so the images are the ones the loader would have produced.
fn decode_rasters(path: &Path) -> BTreeMap<String, TiledImage> {
    let open = || zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok();
    let Some(archive) = open() else { return BTreeMap::new() };
    let names: Vec<String> = archive.file_names().filter_map(Result::ok).filter(|n| n.starts_with("rasters/")).map(|n| n.to_string()).collect();
    drop(archive);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(names.len());
    if threads < 2 {
        return BTreeMap::new();
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: Vec<std::sync::OnceLock<TiledImage>> = names.iter().map(|_| std::sync::OnceLock::new()).collect();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let Some(mut zip) = open() else { return };
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(name) = names.get(i) else { break };
                    let Ok(f) = zip.by_name(name) else { continue };
                    if f.size() > PARALLEL_RASTER_BYTES {
                        continue;
                    }
                    let mut bytes = Vec::with_capacity(f.size() as usize);
                    if f.take(PARALLEL_RASTER_BYTES + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > PARALLEL_RASTER_BYTES {
                        continue;
                    }
                    if let Ok(img) = raster::decode(&bytes) {
                        let _ = done[i].set(img);
                    }
                }
            });
        }
    });
    names.into_iter().zip(done).filter_map(|(name, img)| Some((name, img.into_inner()?))).collect()
}

/// [`read_project`] for a file this program wrote itself and must get back unchanged, whatever
/// parameter values it holds (the Painter import cache).
pub fn load_project_trusted(path: &Path) -> Result<ProjectData, ProjectError> {
    read_project_checked(std::io::BufReader::new(std::fs::File::open(path)?), true, decode_rasters(path)).map(|d| settings_from_file(d, path))
}

fn read_project_checked<R: Read + Seek>(r: R, trusted: bool, decoded: BTreeMap<String, TiledImage>) -> Result<ProjectData, ProjectError> {
    let mut zip = zip::ZipArchive::new(r)?;
    let manifest: Manifest = {
        let f = zip.by_name("manifest.json").map_err(|_| ProjectError::NotAProject)?;
        // A manifest is a few hundred bytes; don't inflate an unbounded one from a hostile file.
        let mut s = String::new();
        f.take(1 << 20).read_to_string(&mut s)?;
        serde_json::from_str(&s).map_err(|_| ProjectError::NotAProject)?
    };
    if manifest.format != FORMAT_NAME {
        return Err(ProjectError::NotAProject);
    }
    if manifest.schema_version > SCHEMA_VERSION || manifest.schema_version == 0 {
        return Err(ProjectError::UnsupportedVersion(manifest.schema_version));
    }
    let mut loader = Loader { zip: &mut zip, cache: BTreeMap::new(), decoded, trusted };
    let mesh = subcraft_mesh::serialize::decode(&loader.bytes(&manifest.mesh)?).map_err(|e| ProjectError::Invalid(format!("mesh: {e}")))?;
    let doc: DocumentV1 = serde_json::from_slice(&loader.bytes(&manifest.document)?).map_err(|e| ProjectError::Invalid(format!("document: {e}")))?;

    let mut texture_sets = Vec::new();
    let mut mesh_maps = MeshMapSet::new();
    for t in &doc.texture_sets {
        if !subcraft_doc::RESOLUTIONS.contains(&t.resolution) {
            return Err(ProjectError::Invalid(format!("texture set {}: unsupported resolution {}", t.name, t.resolution)));
        }
        let mut ts = TextureSet {
            id: TextureSetId(t.id),
            name: t.name.clone(),
            description: t.description.clone(),
            material_slot: t.material_slot,
            resolution: t.resolution,
            mixing: t.mixing,
            albedo_filter: t.albedo_filter,
            udim_tile: t.udim_tile,
            paint_across_udims: t.paint_across_udims && t.udim_tile.is_some(),
            transparent: t.transparent,
            alpha: t.alpha,
            channels: t.channels.iter().map(|c| ChannelDef { kind: c.kind, format: c.format }).collect(),
            user_channel_names: t.user_channel_names.iter().filter(|(k, n)| k.is_user() && !n.trim().is_empty()).map(|(k, n)| (*k, n.clone())).collect(),
            layers: Vec::new(),
            id_color_edits: t.id_color_edits.iter()
                .filter(|e| e.map.is_id() && e.from.iter().chain(&e.to).all(|v| v.is_finite()))
                .map(|e| subcraft_doc::IdColorEdit { map: e.map, from: e.from, to: e.to }).collect(),
        };
        let layers = t.layers.iter().map(|l| loader.layer(l, ts.resolution).map(Arc::new)).collect::<Result<Vec<_>, _>>()?;
        ts.layers = layers;
        let mut maps = BTreeMap::new();
        for m in &t.mesh_maps {
            let img = loader.decode(&m.raster)?;
            if img.width() != img.height() || img.comps() != m.kind.components() {
                return Err(ProjectError::Invalid(format!("{}: unexpected layout for {:?}", m.raster, m.kind)));
            }
            maps.insert(m.kind, img);
        }
        if !maps.is_empty() {
            mesh_maps.insert(ts.id, maps);
        }
        texture_sets.push(ts);
    }

    let resources = unpack_resources(&mut loader, &doc.resources)?;
    Ok(ProjectData { mesh, document: Document { texture_sets }, settings: doc.settings.clone(), resources, mesh_maps })
}

pub fn load_project(path: &Path) -> Result<ProjectData, ProjectError> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    read_project_checked(file, false, decode_rasters(path)).map(|d| settings_from_file(d, path))
}

#[cfg(test)]
mod tests;
