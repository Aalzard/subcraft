//! Undoable document commands. The UI builds a [`Command`] and hands it to
//! [`Session::execute`](crate::Session::execute); widgets never edit the document directly.

use subcraft_core::{ChannelKind, EffectId, LayerId, TextureSetId};
use subcraft_doc::{BlendMode, ContentEffect, ContentEffectKind, FillChannel, Layer, MaskEffect, MaskEffectKind, PartMask, Projection};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NewLayer {
    Paint,
    Fill,
    Folder,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Tool state only. The active stroke retains the settings it captured at begin.
    SetBrushSettings(subcraft_paint::BrushSettings),
    /// Stroke-path tool state (symmetry/lazy mouse), shared by presets and future strokes.
    SetStrokeOptions(subcraft_paint::StrokeOptions),
    /// Tool state only: affects future strokes, without adding document history.
    SetBrushMaterial(subcraft_paint::BrushMaterial),
    Undo,
    Redo,
    /// Jump to a history entry (History panel click).
    JumpToHistory(usize),
    /// End a continuous edit (slider drag): the next change starts a new history entry.
    Seal,
    SelectTextureSet(TextureSetId),
    /// Change a texture set's working resolution (one of `subcraft_doc::RESOLUTIONS`),
    /// resampling its painted rasters; `None` changes every texture set. One undo step.
    SetResolution { texture_set: Option<TextureSetId>, resolution: u32 },
    SetAlbedoFilter { texture_set: TextureSetId, filter: subcraft_image::TextureFilter },
    /// Start the texture set's layer stack transparent (alpha 0) or at the opaque channel
    /// defaults (issue #145).
    SetTransparent { texture_set: TextureSetId, transparent: bool },
    /// Painter's UDIM workflow (issue #581) for every tile of the set's UDIM group: 3D strokes
    /// cross tile borders, and materials, smart materials and new layers go to every tile.
    SetPaintAcrossUdims { texture_set: TextureSetId, on: bool },
    /// Viewport alpha mode, threshold and dithering of a texture set (display only).
    SetAlphaSettings { texture_set: TextureSetId, alpha: subcraft_doc::AlphaSettings },
    SelectLayer(Option<LayerId>),
    SelectLayerTarget { layer: LayerId, target: crate::session::LayerTarget },
    /// Select an effect in the layer's content or mask stack (`None`: the domain itself). Tool
    /// state only: a Paint effect receives strokes; other effects show their Properties.
    SelectEffect { layer: LayerId, target: crate::session::LayerTarget, effect: Option<EffectId> },
    /// Add to the layer's content stack and select it: right above the selected effect of that
    /// stack, else on top. Not on folders; Levels not on Normal.
    AddContentEffect { layer: LayerId, kind: ContentEffectKind },
    RemoveContentEffect { layer: LayerId, effect: EffectId },
    /// Replace an effect (matched by id); coalesces while dragging.
    SetContentEffect { layer: LayerId, effect: ContentEffect },
    /// Destination is a bottom-to-top index in the layer's content stack.
    MoveContentEffect { layer: LayerId, effect: EffectId, index: usize },
    /// Same-stack visual reorder; resolve UUID anchors against the current document on release.
    DropEffect { source: crate::effect_stack::EffectAddress, target: crate::effect_stack::EffectAddress, side: crate::effect_stack::DropSide },
    DuplicateContentEffect { layer: LayerId, effect: EffectId },
    /// Remove several effects of one stack (Delete with effects selected). One undo step.
    RemoveEffects { layer: LayerId, target: crate::session::LayerTarget, effects: Vec<EffectId> },
    /// Copy each effect right above its original (Ctrl+D); the topmost copy becomes selected.
    DuplicateEffects { layer: LayerId, target: crate::session::LayerTarget, effects: Vec<EffectId> },
    /// Move the effects one step up or down their stack (Alt+Up / Alt+Down). Nothing happens,
    /// and no undo step is added, when they are already at that end.
    NudgeEffects { layer: LayerId, target: crate::session::LayerTarget, effects: Vec<EffectId>, up: bool },
    RenameEffect { layer: LayerId, target: crate::session::LayerTarget, effect: EffectId, name: String },
    /// Drop one or more effects of `source`'s stack (`source.effect` is the grabbed one; it is
    /// always included): reorder them inside the stack, or move them to another layer of the
    /// same texture set. `copy` (Alt held) leaves the originals and drops copies. One undo
    /// step; stale or unchanged drops do nothing.
    DropEffects { source: crate::effect_stack::EffectAddress, effects: Vec<EffectId>, to: crate::effect_stack::EffectDrop, copy: bool },
    /// Insert above the selected layer (or at the top) of the selected texture set and select it.
    /// A selected empty folder receives the new layer instead (Painter).
    AddLayer(NewLayer),
    /// Insert a ready-made layer (material preset, smart material) like [`Command::AddLayer`].
    InsertLayer { layer: Box<Layer>, label: String },
    /// Add a material channel (Ambient Occlusion, Emissive, Opacity…) to a texture set and
    /// enable it on the brush. No-op when the set already has it.
    AddChannel { texture_set: TextureSetId, kind: ChannelKind },
    /// Add several channels to a texture set as one undo step (the "Add channels" window).
    /// Channels the set already has are skipped; no-op when none is new.
    AddChannels { texture_set: TextureSetId, kinds: Vec<ChannelKind> },
    /// Remove a channel from a texture set (layers keep their data for it, so adding the channel
    /// back, or undo, restores it). A set keeps at least one channel.
    RemoveChannel { texture_set: TextureSetId, kind: ChannelKind },
    /// Change a channel's storage format (export bit depth).
    SetChannelFormat { texture_set: TextureSetId, kind: ChannelKind, format: subcraft_doc::ChannelFormat },
    /// Name a user channel (User0-User15) of a texture set; an empty name goes back to "User N".
    /// One undo step.
    RenameUserChannel { texture_set: TextureSetId, kind: ChannelKind, name: String },
    /// [`Command::InsertLayer`] that first adds these channels to the selected texture set when it
    /// lacks them (an imported texture set brings an Ambient Occlusion map). One undo step.
    InsertLayerWithChannels { layer: Box<Layer>, channels: Vec<ChannelKind>, label: String },
    /// One part can span texture sets; insert all its layers atomically.
    InsertPartLayers { layers: Vec<(TextureSetId, Box<Layer>)>, label: String },
    /// Swap a texture set's whole layer list (bottom-to-top) in one history entry; used when an
    /// external editor's changes come back (Edit in PhotoCraft). Selection keeps its layer if it
    /// still exists.
    ReplaceTextureSetLayers { texture_set: TextureSetId, layers: Vec<std::sync::Arc<Layer>>, label: String },
    /// Atomic combined edit, retaining the node's UUID.
    ReplaceLayer { layer: LayerId, replacement: Box<Layer>, label: String },
    /// Give the layer a black mask (if it has none) and append these effects (smart mask).
    ApplyMaskEffects { layer: LayerId, effects: Vec<MaskEffectKind>, label: String },
    /// Insert mask effects at a position of the layer's mask stack: right above `above`, or at
    /// the bottom when it is `None` (a Shelf item dropped between effect rows). The last one
    /// becomes the selection.
    /// `blends` gives the blend mode and opacity of each effect, in order; a missing entry (an
    /// empty list for plain effects) means Normal at 100%.
    InsertMaskEffects { layer: LayerId, effects: Vec<MaskEffectKind>, blends: Vec<(BlendMode, f32)>, above: Option<EffectId>, label: String },
    /// The same for one content effect.
    InsertContentEffect { layer: LayerId, kind: ContentEffectKind, above: Option<EffectId> },
    /// Like `ApplyMaskEffects`, but the mask's previous effects go first (Painter: a smart mask
    /// dropped with Ctrl or Alt). What was painted into the mask stays.
    ReplaceMaskEffects { layer: LayerId, effects: Vec<MaskEffectKind>, label: String },
    /// A smart mask whose effects carry blend modes and opacities: give the layer a black mask
    /// (if it has none) and append these effects, or with `replace` put them in place of the
    /// mask's effects. The effects get fresh ids.
    ApplyMaskStack { layer: LayerId, effects: Vec<subcraft_doc::MaskEffect>, replace: bool, label: String },
    DeleteLayer(LayerId),
    /// Painter's "Paste as instance": above the selected layer, one instance of each of these
    /// layers of the selected texture set. An instance follows its source (content, content
    /// effects, mask) and is read-only apart from its name, visibility, blending and colour.
    PasteAsInstance(Vec<LayerId>),
    /// Painter's "Instantiate across texture sets": an instance of each of these layers on top
    /// of the stack of each of these texture sets (the layers' own set is skipped).
    InstantiateAcross { layers: Vec<LayerId>, texture_sets: Vec<TextureSetId> },
    /// Turn these instances into ordinary layers that keep what they show now (Painter's
    /// "flatten instanced layers"). An empty list means every instance in the project.
    BreakInstances(Vec<LayerId>),
    DuplicateLayer(LayerId),
    /// Multi-select operations: one undo step each. All layers must be in the same texture set;
    /// a layer inside another selected layer is covered by it.
    DeleteLayers(Vec<LayerId>),
    DuplicateLayers(Vec<LayerId>),
    SetLayersVisible { layers: Vec<LayerId>, visible: bool },
    /// Paste copied layers above the selected layer of the selected texture set (any project).
    PasteLayers(std::sync::Arc<crate::clipboard::LayerClip>),
    /// Painter's Paste layer content: replace this layer's content (paint or fill) and content
    /// effects with those of the single copied layer. Name, mask, blending and position stay.
    PasteLayerContent { layer: LayerId, clip: std::sync::Arc<crate::clipboard::LayerClip> },
    /// Paste copied effects into this layer's matching stack: right above the selected effect
    /// of that stack, else on top.
    PasteEffects { layer: LayerId, clip: std::sync::Arc<crate::clipboard::EffectClip> },
    RenameTextureSet { texture_set: TextureSetId, name: String },
    /// Texture Set Settings > Channels mixing dropdowns (normal, height to normal, AO, UV padding).
    /// One undo step.
    SetMixing { texture_set: TextureSetId, mixing: subcraft_doc::MixingSettings },
    /// Rename a texture set back to the name of the mesh material it paints (Painter's "Reset name
    /// to original name"). One undo step; no-op when the name is already the original.
    ResetTextureSetName(TextureSetId),
    /// Set the description shown under the name in the Texture Set List. One undo step.
    SetTextureSetDescription { texture_set: TextureSetId, description: String },
    /// The Texture Set List visibility menu: Show All, Hide All, Invert Show/Hide. View state only,
    /// like `SetTextureSetHidden`; it also leaves Focus mode.
    SetTextureSetsVisibility(SetsVisibility),
    /// Painter's Focus mode: only the selected texture set is shown, and the view follows the
    /// selection until it is turned off. View state only.
    SetTextureSetFocus(bool),
    /// Solo mode (view state, no history): only the selected layer shows in the viewports (#775).
    SetSolo(bool),
    /// Show or hide a texture set's part of the model in the viewport. View state only: not saved,
    /// no undo step.
    SetTextureSetHidden { texture_set: TextureSetId, hidden: bool },
    /// Forget one baked mesh map of a texture set (Texture Set Settings > Mesh maps > X). Not an
    /// undo step; bake again to get it back. No-op when the map is not baked.
    ClearMeshMap { texture_set: TextureSetId, kind: subcraft_core::MeshMapKind },
    /// ID color editor: show color `from` of ID map `map` (the ID map or an additional one) as
    /// `to` in this texture set, and switch every ID Color mask of the set that reads `map` and
    /// uses `from` to `to` (one undo step).
    EditIdColor { texture_set: TextureSetId, map: subcraft_core::MeshMapKind, from: [f32; 3], to: [f32; 3] },
    /// Wrap the layer into a new folder.
    GroupLayer(LayerId),
    /// Painter's flatten (Ctrl+M): each layer or folder (not those inside another of them)
    /// evaluated into a new paint layer of rasters right above it; the source stays, hidden.
    /// The new layer becomes the selection. One undo step.
    FlattenLayers(Vec<LayerId>),
    /// Show only this texture set's part of the model, or everything again when it is already
    /// the only one shown (Painter's Alt+Q). View state only, like `SetTextureSetHidden`.
    IsolateTextureSet(TextureSetId),
    /// Put several layers of one texture set into one new folder, created where the topmost of
    /// them was; their stacking order is kept (Painter's Ctrl+G). One undo step.
    GroupLayers(Vec<LayerId>),
    MoveLayer { layer: LayerId, parent: Option<LayerId>, index: usize },
    /// Visual layer-tree drop. The controller validates UUIDs, cycles and insertion indices.
    DropLayer { texture_set: TextureSetId, layer: LayerId, target: crate::layer_tree::DropTarget },
    /// Drop several layers at once (they keep their stacking order), or copies of them when
    /// `copy` (Ctrl held, Painter's Ctrl + drag duplicate). One undo step.
    DropLayers { texture_set: TextureSetId, layers: Vec<LayerId>, target: crate::layer_tree::DropTarget, copy: bool },
    /// One step up / down among siblings (up = towards the top of the stack).
    MoveUp(LayerId),
    MoveDown(LayerId),
    SetVisible { layer: LayerId, visible: bool },
    SetFolderExpanded { layer: LayerId, expanded: bool },
    Rename { layer: LayerId, name: String },
    SetBlendMode { layer: LayerId, channel: ChannelKind, mode: BlendMode },
    /// Coalesces with neighbouring opacity edits of the same layer/channel until [`Command::Seal`].
    SetBlendOpacity { layer: LayerId, channel: ChannelKind, opacity: f32 },
    /// Painter's "Apply to all channels": give every channel of the layer the blend mode and /
    /// or the opacity `from` has. A mode a channel cannot use is skipped there.
    SetBlendAllChannels { layer: LayerId, from: ChannelKind, mode: bool, opacity: bool },
    /// Paste copied blending options (mode and opacity per channel) onto these layers; channels
    /// a layer does not blend, or modes it cannot use, are skipped. One undo step.
    PasteBlending { layers: Vec<LayerId>, blend: std::collections::BTreeMap<ChannelKind, subcraft_doc::ChannelBlend> },
    /// Colour tag of these layers (`None` clears it). One undo step.
    SetLayerColor { layers: Vec<LayerId>, color: Option<subcraft_doc::LayerColor> },
    /// Alpha lock of these paint layers (issue #791): strokes only recolor what each channel
    /// already covers. Other layers are skipped. One undo step.
    SetAlphaLock { layers: Vec<LayerId>, locked: bool },
    /// Procedural material (ADR-0047): set one exposed parameter of `layer` and write every
    /// property bound to it. Coalesces like opacity while a slider is dragged.
    SetMaterialParam { layer: LayerId, param: String, value: subcraft_doc::ParamValue },
    /// Every parameter of `layer`'s material back to its default (one undo step).
    ResetMaterialParams(LayerId),
    /// Attach, replace or (`None`) remove the parameters and bindings of `layer`. The layers
    /// themselves stay as they are until a parameter is set.
    SetMaterialControls { layer: LayerId, controls: Option<Box<subcraft_doc::MaterialControls>> },
    /// Coalesces like opacity.
    SetFillChannel { layer: LayerId, channel: ChannelKind, fill: FillChannel },
    /// Atomic independent toggle or solo (Alt-click), preserving every source and strength.
    ToggleFillChannel { layer: LayerId, effect: Option<EffectId>, channel: ChannelKind, solo: bool },
    ToggleBrushChannel { channel: ChannelKind, solo: bool },
    /// Turn `channel` on for a fill layer. If the texture set lacks it, the channel is added to the
    /// set (every layer gets its blend entry) in the same undo step.
    AddFillChannel { layer: LayerId, channel: ChannelKind },
    SetFillProjection { layer: LayerId, projection: Projection },
    AddMask { layer: LayerId, white: bool },
    /// Painter's "Add mask with height combination": a black mask with a Compare Mask on Height
    /// (this layer above the layers below), and the layer's Height blending set to Normal. Replaces
    /// an existing mask, like Add Mask. One undo step.
    AddHeightCombinationMask(LayerId),
    RemoveMask(LayerId),
    CopyMask(LayerId),
    PasteMask(LayerId),
    /// Non-destructive inversion of the evaluated mask, appended as an editable effect.
    InvertMask(LayerId),
    /// Painter's "Invert mask background": invert the mask's painted base (white and black
    /// swap, painted strokes included); its effects stay as they are.
    InvertMaskBase(LayerId),
    /// Painter's "Clear mask": remove what was painted into the mask's base, back to its plain
    /// background value; its effects stay.
    ClearMask(LayerId),
    /// Clear a paint layer's content: every channel back to empty (transparent); its mask,
    /// effects, blending and opacity stay. Path and text layers are refused (their rasters are
    /// drawn from the path / text). One undo step, none when there was nothing painted.
    ClearLayerContent(LayerId),
    /// Destination is a bottom-to-top index in this mask's own effect stack.
    MoveMaskEffect { layer: LayerId, effect: EffectId, index: usize },
    DuplicateMaskEffect { layer: LayerId, effect: EffectId },
    SetMaskEnabled { layer: LayerId, enabled: bool },
    /// Add to the mask's stack and select it: right above the selected effect of that stack,
    /// else on top.
    AddMaskEffect { layer: LayerId, kind: MaskEffectKind },
    RemoveMaskEffect { layer: LayerId, effect: EffectId },
    /// Replace an effect (matched by id); coalesces while dragging.
    SetMaskEffect { layer: LayerId, effect: MaskEffect },
    /// Replace the picked colors of an ID Color Mask effect. Never coalesces: every pick or
    /// removal is its own undo step (ADR-0041).
    SetIdColors { layer: LayerId, effect: EffectId, colors: Vec<[f32; 3]> },
    /// Show the layer only on these mesh parts (`None` = everywhere).
    SetParts { layer: LayerId, parts: Option<PartMask> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandError {
    LayerNotFound,
    TextureSetNotFound,
    NotAFillLayer,
    NoMask,
    /// A paint stroke is in progress; finish it first.
    StrokeInProgress,
    Invalid(String),
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::LayerNotFound => f.write_str("layer not found"),
            CommandError::TextureSetNotFound => f.write_str("texture set not found"),
            CommandError::NotAFillLayer => f.write_str("not a fill layer"),
            CommandError::NoMask => f.write_str("layer has no mask"),
            CommandError::StrokeInProgress => f.write_str("a stroke is in progress"),
            CommandError::Invalid(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for CommandError {}

/// Entries of the Texture Set List visibility menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetsVisibility {
    ShowAll,
    HideAll,
    /// Shown sets become hidden and hidden sets shown.
    Invert,
}
