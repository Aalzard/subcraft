# Changelog

What changed in SubCraft, newest first. Download the latest build from the
[Releases page](https://github.com/Aalzard/subcraft/releases/latest).

## Unreleased

### Changed
- MCP server and `subcraft-mcp --script`: `bake_mesh_maps` bakes ambient occlusion, curvature, thickness and bent normal on the GPU when there is a hardware one, instead of loading every CPU core. `use_gpu: false` keeps a bake on the CPU. Plugins inside the app still bake on the CPU unless they pass `use_gpu: true`.

## 0.8.4 - 2026-12-21

Same project schema as 0.8.0 to 0.8.3 (21).

### Added
- Settings > General > Title bar: keep all window buttons, show the close button only (GNOME style), or use the system title bar. Applies at once, no restart (issue #822).

### Changed
- Edit in PhotoCraft finds PhotoCraft where its installer puts it (it said "not installed" on normal Windows installs), and asks where it is once if it still can't.

### Fixed
- Windows: the brush paints again and mouse buttons no longer all orbit the view when the mouse arrives as pointer input (issue #814).
- Mask Fill effect: the Pattern dropdown with Procedural on was stuck on Clouds. Non-uniform Blur's Blur map and Color Match's Source Color Mode dropdowns had the same bug (issue #818).
- Brush presets: the Rename field no longer closes when clicked, the brush header offers Save to preset when the brush changed since a preset was loaded, and a preset created from a changed built-in becomes the active preset (issue #815).
- A window closed in fullscreen (F11) reopened fullscreen, where Maximize/Restore did nothing and the window edges could not be dragged. It now reopens maximized, and Restore leaves fullscreen.
- Opening a project no longer spikes RAM (up to ~600 MB per 8K texture set) while the viewport UV padding is built.

## 0.8.3 - 2026-12-18

Same project schema as 0.8.0 to 0.8.2 (21).

### Added
- Touchscreen gestures in the 3D and 2D views: one finger orbits, two fingers pan, pinch zooms and twist rotates. Settings > General > Touch input picks Camera only or Like a mouse, and Touch-friendly controls makes buttons bigger (issue #805).
- Stencil: a "Stencil on" badge with Clear stencil in the 3D and 2D views, and On plus a clear button in the closed Stencil header.

### Changed
- Blender navigation scheme: a plain right mouse drag orbits as well as middle mouse (issue #806).
- Colour picker: Normal swatches show their stored values (128, 128, 255), and "Pick a colour" samples the swatch's own channel like the Eyedropper tool, also in the 2D view. A new setting reads the screen colour instead (issue #804).

### Fixed
- Painted low-poly models no longer show thin unpainted lines along polygon edges in the 3D and 2D views (UV padding around islands).
- Strokes no longer bleed through thin shells or layered geometry to the surface behind.
- subcraft-mcp exits cleanly when its client goes away.

## 0.8.2 - 2026-12-15

Same project schema as 0.8.0 and 0.8.1 (21). A layer with Lock alpha on opens in 0.8.1 with the lock off.

### Added
- Lock alpha on paint layers: right-click a paint layer > Lock alpha. Strokes only recolour what the layer already covers (issue #791).
- Pen paths: Alt+click a point to delete it (issue #797), and Mirror path X / Y / Z mirrors a path across the model's symmetry plane (issue #796).
- Settings > General > Camera > Zoom axis: zoom with a vertical (default) or horizontal drag (issue #795).
- Middle mouse drag scrolls any panel or menu (issue #798).
- Shelf: right-click a saved smart material or mask > Category to show it under Metal, Paint, etc., or under a new category tab of your own.

### Fixed
- Low-poly self bakes (no high poly): no edge wear on every smooth-shaded polygon edge, no random black AO spots where UV islands overlap, and no dark AO speckles or fake edge wear on faces with flipped winding.

## 0.8.1 - 2026-12-05

Same project schema as 0.8.0 (21): 0.8.0 and 0.8.1 open each other's projects.

### Added
- Windows: pen pressure works with Windows Ink off (Wintab). Settings > General > Tablet input picks Automatic, Windows Ink or Wintab.
- The Layers panel shows the layer and folder count (hover for details).

### Changed
- Render mode is fast again on integrated and low-end GPUs: the path tracer uses a lean shader when no material uses extended channels or HDRI sampling.
- Painting on a layer near the bottom of a big layer stack is much faster (about 330 ms to about 31 ms per dab on a 40-layer 2K test).

### Fixed
- Windows Ink: the pen's side button right-clicks, and its middle click lands under the pen instead of at the mouse position.
- A DX12 driver reset no longer crashes with "called Result::unwrap() on an Err value: Lost"; it shows the restart-in-safe-mode dialog (issue #786).

## 0.8.0 - 2026-11-30

Projects saved with 0.8.0 use project schema 21, so 0.7.0 cannot open them. 0.8.0 opens older projects.

### Added

#### Substance archives (.sbsar)
- Substance generators: add a .sbsar with a mask output to a layer's mask. It renders from the baked mesh maps and its parameters show in Properties.
- Substance filters: an .sbsar that reads the channels it outputs goes on a layer's content and renders from the layers below.
- Assets panel: Substance materials and generators from your libraries, added by click or drag. Smart masks keep Substance generators live.

#### Painting and layers
- Solo mode: Alt+click a layer to see only that layer.
- Pen pressure can drive Stroke opacity.
- Alt+click removes an ID color from an ID Color Mask.
- Bigger layer colour tags.

#### Workspace
- Settings > General > Accent color sets your own accent colour in every theme, and a new Monochrome theme.
- Fullscreen (F11) and Immersive mode (Shift+F11).
- Portable mode: a `portable` folder next to the app keeps all settings and data there.
- The Add effect menu and the filter and generator dropdowns are searchable.
- MCP: layer views show Substance materials and generators with their graph and values.

### Changed
- Material finishes (Powder Coated, Grinded, Rough, Raw, Brushed, Grainy) show their surface relief in the 3D view and exported normal maps (issue #760). Galvanized spangles have visible relief.

### Fixed
- Discord invitation buttons work again.
- Hidden layers and layers in hidden folders can no longer be painted.
- Loading a very dense high poly for baking no longer crashes the bake preview; it shows the low poly only (issue #634).
- With Paint across UDIM tiles, Substance generators and map-reading graph layers render from each tile's own baked maps.
- Substance filters brought in by a smart material or a pasted layer render from their new stack.

## 0.7.0 - 2026-11-27

### Added

#### Baking
- Additional ID maps (ID 2 to ID 9), each baked from its own high-poly file or colour source. Use them in ID Color Masks, the mesh map views, fill inputs, the Generator dropdown, the ID colors editor and export.
- Skew correction with edge protection (Average normals > Skew correction), and paint a skew map or a cage push map as layer masks (Bake window > Skew map / Cage push map).
- Opacity map (high-poly coverage, for cut-outs).
- Curvature auto tonemapping per texture set and UDIM tile, plus manual Min / Max.
- 8192 bake size, with a RAM warning. The Baked Mesh Maps export keeps maps baked above the texture set size at full size.
- Bake settings per texture set, with Apply checked and Sync all settings to all texture sets.
- AO "Ignore backface".
- Baking can use several graphics cards at once: pick them in Preferences (issue #731).

#### Painting and layers
- Brush material images can be stamped with each dab ("Mapping: Brush stamp"), so normal, height and colour details follow the brush like in Painter.
- Planar fill projections get Depth culling (with Hardness), so the image no longer prints through the model onto hidden surfaces.
- Clear layer content in the layer right-click menu (issue #739).
- Ctrl+Shift+D opens Instantiate across texture sets.
- Mesh Map generator: pick which R, G, B channels of a colour mesh map drive the mask (issue #732).
- .sbsar layers read the texture set's baked mesh maps (AO, curvature, normals, position, thickness and more) through their image inputs (issue #682).

#### Viewport and workspace
- Click the axis indicator, or press Alt+1 / 3 / 7 (Ctrl+Alt for the opposite side), for Front, Back, Right, Left, Top and Bottom views (issue #740).
- Normal mixing, Height to normal method and AO mixing now show in the 3D view, not only at export.
- Panel tabs that don't fit wrap onto more rows instead of scrolling (Settings > General > Stack panel tabs on more rows, on by default) (issue #637).

#### Plugins
- Plugins are folders with scripts and assets. Install one from a .zip, switch it on or off in Plugins > Manage plugins..., and share it. Two example plugins are included.

### Changed
- Exported baked normal maps follow the project's DirectX / OpenGL setting.
- Screen-space reflections blur with roughness, and SSR, contact shadows and SSAO no longer appear in channel and bake map views (issues #729, #730).

### Faster
- Smart materials and project opening: procedural noise is evaluated per tile (about 40% faster), and non-Normal blend modes blend about 2.8 times faster.
- Cells, Pores, Brushed, Speckles and Streaks patterns compute 1.6 to 2.6 times faster, and blur filters in layer stacks run about 30% faster. Results are bit-identical.

### Fixed
- A quick bake or auto-rebake of one map no longer re-bakes the additional ID maps.

## 0.6.0 - 2026-11-24

### Added

#### Viewport and rendering
- The 3D view shades clear coat, sheen, anisotropy, subsurface scattering, translucency and transmission (glass). A texture set without these channels looks exactly as before.
- Displacement preview (View menu): the 3D view subdivides the model and moves it by Height and Displacement, with a subdivision level (Auto, or 0 to 4). Shadows, AO and the brush all follow the displaced surface.
- New Contact shadows and Screen-space reflections post effects.
- Path tracer: renders clear coat, sheen, anisotropy, subsurface scattering, translucency, glass and cut-out opacity, draws the HDRI as a backdrop and samples it for much less noise, and has depth of field.

#### Smart materials
- Procedural materials: 11 new materials in the Smart Materials shelf (category Procedural) that come with their own sliders. Painted Metal, Rusted Steel, Brushed Metal, Polished Metal, Hammered Metal, Aged Copper, Worn Plastic, Rubber, Concrete, Leather and Wood. Apply one, select its folder, and the Properties panel shows a Material parameters section: colours, edge wear, chips, rust amount, dirt, pattern scale, roughness, bump and a seed. Change them at any time; they are saved in the project, kept when you duplicate the folder or save it to your library, and each drag is one undo step. The layers inside stay normal layers, so you can still edit them by hand.
- 17 more procedural materials with sliders: Enamel Paint, Cast Iron, Anodized Aluminium, Blued Steel, Aged Bronze, Glossy Plastic, Carbon Fibre, Canvas, Denim, Granite, Marble, Sandstone, Rough Rock (with moss), Painted Plaster, Cracked Leather, Wood Planks and Varnished Wood. That makes 28 in the Procedural category.
- 17 weathered smart materials built on the material filters and the Mask Builder, each with Wear, Age and Dirt sliders: Rusty Painted Steel, Chipped Enamel, Scuffed Gun Metal, Worn Leather Strap, Dusty Plastic, Galvanized Steel, Powder Coated Metal, Hammered Copper, Raw Steel Plate, Weathered Painted Wood, Worn Canvas, Weathered Concrete, Perished Rubber, Chipped Painted Plastic, Worn Denim, Worn Wool (with a Nap slider) and Weathered Limestone. At high Wear the chips have hard borders.
- Stylized (hand-painted) smart materials for game art: Stylized Metal, Gold, Wood, Stone, Cloth and Leather. Large flat colour patches and bold strokes, and three shared sliders: Edge highlight, Cavity shade and Baked light (0 keeps the Base Color unlit for a lit engine). Each also has Comic Book, Watercolor and Oil Paint style toggles (off by default).
- Make your own material sliders. On a fill layer or a folder, open Material parameters in Properties and choose Add parameter: pick a setting of that layer, its mask, a layer inside it or a material filter on it (colour, roughness, opacity, pattern scale, a generator's level, rust amount, and so on) and it becomes a slider that starts at the value it has now. The gear lets you rename a slider, change its range, remove it, or make the current values the defaults. Save the folder to your library and it keeps its sliders.
- One material slider can drive several settings. In the gear mode of Material parameters, "Also drive..." adds another setting to a slider (for example one Wear slider for two masks), and each setting shows a small formula you can edit, such as `wear * 0.5` or `1 - wear`. A formula with a mistake is not applied and the reason is shown under it.
- New patterns for fills and masks: Weave, Twill (denim), Veins (marble), Planks and Knots.
- Cloth sheen: Canvas and Denim have a Sheen slider, and applying one adds the Sheen channels to the texture set in the same undo step.
- Physical size for fills: Fill Properties > UV transformations > Scale can be set to Physical size, one repeat in centimetres, so a pattern keeps its real size across parts with different UV density. FBX models remember their file unit.

#### Filters
- Material filters, as Painter's MatFinish and MatFX. One filter rewrites Base Color, Roughness, Metallic and Height of the material below it together, in object space, so nothing follows a UV seam. Find them in a layer's effect menu under Add material filter, or in the Shelf's Filters tab (with rendered thumbnails); on a Passthrough layer they process everything below.
  - Finishes: Galvanized, Hammered, Powder Coated, Grinded, Rough, Raw, Brushed Linear, Grainy and Perforated Circles.
  - Effects: Edge Damages (with a Contrast setting for hard chips), Rust Weathering, Peeling Paint, Detail Edge Wear, Water Drops, HBAO and Shut Line.
  - Baked Lighting Stylized: multiplies the Base Color by a painted sun, sky and ground light and the baked AO, for stylized or unlit targets.
- Stylization filters: MatFX Comic Book (cel tones and ink borders), MatFX Watercolor (paint film, pigment at wash edges, paper blotches) and MatFX Oil Paint (overlapping brush strokes that follow the shapes). They work on content and masks.
- Fill Area Mask and Fill Area Color: find the areas a painted outline closes off and fill them, as a mask or with a colour (or the outline's average colour), with no halo at the outline.
- PBR Validate filter: colours the Base Color green where it is physically plausible, red where it is too dark, blue where it is too bright and yellow where Metallic is neither 0 nor 1.
- Non-uniform Blur and Color Match filters. Blur Slope gets Source Type (Previous input) and Blending Mode (Blur / Min / Max). All three can read imported images (blur map, custom noise, source and target colours) or an anchor point.

#### Generators and smart masks
- Dripping Rust generator: rust on edges and in cavities with drips running down the surface and across UV seams, with Rust Spreading, Drips Length, Drips Intensity and the usual grunge controls.
- Fiber Glass Edge Wear generator: the Edge wear model with a woven glass mat. Loose fibres run out past the solid wear.
- Mask Builder generator (Painter's legacy Mask Editor): Grunge, AO, Curvature, Top/Down Gradient, World Space Normal, Scratches and Scatter sliders that add up to one mask, and a global Level, Contrast and Invert.
- 19 new smart masks made of several effects with blend modes: Dust Occlusion, Sharp Dirt, Ground Dirt, Dust from Above, Moss, Edges Scratched, Surface Worn, Stains and Scratches, Oxidation, Spots, Leaks, Dirt and Leaks, Paint Old, Edge Drips, Long Leaks, Soft Run-off Stains, Fibre Glass Wear, Frayed Edges and Threadbare Cloth.

#### Painting
- Heal option for the Clone tool: copies the detail of the source but keeps the tone of the place you paint.
- Stroke stabilizer presets (Off, Light, Medium, Strong, Rope), smoothing that follows pen speed, and Post-smoothing, which redraws the stroke along a smoothed path when the pen lifts.
- Shape fill tool: drag a rectangle or ellipse in the 3D or 2D view to fill it with the brush material, with rounded corners and feather. Shift for square or circle, Ctrl from the centre.
- Liquify: the Smudge tool has a Push mode that moves the paint itself along the stroke, and a "Liquify Push" brush.
- Particle brushes: Rain Streaks, Leaking Drips and Burn Marks release particles that run over the model's surface and paint trails.
- Pen tilt and barrel rotation can drive brush angle, size, flow and flatness (Brush > Pen tilt). Windows and Wayland; X11 stays pressure only.
- Image decals: drop a texture on the model and choose "Place as a decal here", then slide, turn and scale it. An image whose name names a channel (normal, height) fills that channel. Planar projections get "Wrap around edges", so a decal folds over hard edges like a sticker.
- "Use as stencil" for Shelf alphas and textures, and drag and drop of them onto the Stencil block.
- 2D view: a UDIM tile picker (previous / next and a grid laid out like UV space).

#### Stitches
- Stitches with the Pen tool: choose the stitch first, then click along the seam. 14 stitches, drawn as twisted thread: Straight, Cross, Zigzag, Staggered, Saddle, Double, Seam Holes and the new Whip, Blanket, Chain, Herringbone, Baseball, Triple and Cord.
- Stitches lie on the model's surface and continue over UV seams, spaced evenly, with a short settings block (size, spacing, thread colour, raised), one-click needle holes and an "Add seam groove" button.
- Auto Stitcher: places stitch rows along UV seams, open borders or a mask edge as smooth curves, one editable path per row.
- Stitch tiles: lay your own colour, height and normal images along a path, with three samples (Saddle Leather, Denim Topstitch, Zipper). They cross UV islands too.
- Easy to find: a Stitches button in the tool rail, Edit > Stitches, and a guide page (Help > Stitches guide).

#### Models, baking and projects
- Multiple UV sets: models keep all their UV layouts (glTF TEXCOORD_1+, FBX UV layers), and each texture set can be painted with any of them (Texture Set Settings > UV set).
- Edit > Edit UV islands: select islands in the 2D view, then move, rotate, scale or flip them with a live preview. Painted layers follow. Like Auto UV, this clears the undo history.
- Substance archives (.sbsar) load as layers with their parameters as sliders, rendered in the background (open-sbsar engine, issue #682).
- Open MaterialCraft materials (.mcmat, .mcraft, .sbs) as fill layers whose exposed parameters stay live controls, cooked by MaterialCraft's own engine. Their mesh map inputs (curvature, AO, world normal and so on) read the texture set's baked maps. Graph layers render again when a new bake changes the maps they read.
- Bake presets: Fast preview, Standard and High quality, plus your own, saved to the library and shared across projects.
- GPU baking now also does Bent normal, the high-poly projection (Normal, Height, ID, Position and the other projected maps) and bakes with Match by name (`_low` / `_high`), which used to fall back to the CPU.
- Version history: each Save keeps the file it replaces (10 by default, Settings > Autosave > Versions); File > Version history lists them and restores one.
- Live link (File > Live link...): pick a Unity, Unreal or Godot project and SubCraft re-exports the textures into it a second after each edit. Godot also gets a ready material per texture set.
- Scripting: Rhai scripts (`.rhai`) drive SubCraft through the same tools as the MCP server, from the new Plugins menu or headless with `subcraft-mcp --script`.

#### Linux
- Releases include a Linux AppImage and a Flatpak bundle. The in-app updater is off inside both and says how to update.

### Changed
- Project files are now schema 19 (new graph layers). SubCraft 0.5.x cannot open projects saved by 0.6.0.
- Tri-planar projection: "Different on every side". Each of the six sides shows its own part of a pattern or texture, so round objects no longer show the same shapes mirrored left and right. On for new fills, masks and materials; saved projects keep their look, and the checkbox under Hardness turns it on for them.
- 3D view lighting is closer to Painter: rough metals no longer go dark, AO also dims reflections in cavities, the HDRI blur matches the roughness (and uses up to 2048 px of the HDRI), and shadows are soft.
- Better procedural materials: darker, redder rust; denim twill and marble veins; real wood grain and knots; concrete aggregate and hairline cracks; patchy leather cracks; rubber scuffs; crisper edge wear on the hard materials; pits, chips and cracks dent the surface; Stylized Gold's dark patches are warm orange instead of olive.

### Faster
- Anisotropic Kuwahara, MatFX Comic Book and MatFX Watercolor are about 2.6 times faster.

### Fixed
- UDIM with "Paint across UDIM tiles" on: adjusting a material (fill channels, projection, mask and effects, procedural sliders, or dropping a new material onto it) now changes it on every tile, so one material controls the whole object (issue #581).
- Normal maps on planar, spherical, cylindrical, warp, rotated UV and tri-planar fill projections now turn with the projection, so bumps are lit from the right side.
- Smart masks lost their blend modes and opacities when saved and applied again, or when dropped between effect rows.
- A Heal stroke could hang painting for good, a Dripping Rust generator could freeze while being composited, and a stack with an image fill and a filter or micro details could freeze the viewport or an export under load.
- Stale 3D view after changing Height or Normal under an HBAO / Detail Edge Wear filter or a generator with micro details.
- Blur Slope Min / Max no longer leaves ribs on thin diagonal lines.
- Edit UV islands keeps the chosen pivot after Apply, and keeps each UDIM tile's number and grouping.
- The orange line on the active tab no longer slides out of its panel when a crowded tab row is scrolled (issue #637).
- A stitch row's layer is renamed when its stitch is changed (names you typed stay).
- UDIM: changing a Substance or MaterialCraft graph layer's parameters updates it on every tile when "Paint across UDIM tiles" is on.
- MatFX Oil Paint and MatFX Watercolor no longer show a tile-repeated result in the viewport when the layers under them are flat.

## 0.5.0 - 2026-11-22

### Added
- Generators: Use Micro Details, as in Substance Painter. Dirt, Edge wear, Ambient Occlusion, Concave and Curvature / AO mesh map generators can also read the Normal and Height of the layers below them (inside smart-material folders too), so wear catches the small raised details of a material and dirt settles into its small grooves. One checkbox and an Amount slider, with Painter's finer controls in a fold-out. Older projects open unchanged.
- Edge wear: new Edge wear generators start at better defaults, and low Wear gives a thin line along the edge that grows with Wear and disappears at 0. Spread reaches much further, rounded edges wear too, and the breakup looks like chipped paint. The ring of wear that could show at the pole of a sphere is gone.
- Eyedropper: picking from a painting tool goes back to it after one pick, so P then click picks a colour without leaving the Brush (issue #619). Chosen from the toolbar while no painting tool was in use, it stays for more picks.
- Eyedropper: a pick samples every channel the brush paints, not only the colour. Painting colour and normals picks both, so strokes keep the lighting of what is under them, for a painterly look (issue #620). A brush that paints only colour picks the colour as before; Shift+click still picks the whole material.
- Reset to default everywhere (issue #609): Ctrl+click a setting, or right-click its name, to put its default back in the brush settings (Brush, Alpha, Stencil, Smudge, Scatter, stamp brushes, brush material), layer and fill properties, generators and the Mask Editor, filters, effects, text, pen paths, shader settings, the Bake window, Preferences and texture set alpha. A dot before a setting's name marks the ones you changed. In the toolbar menus (symmetry, lazy mouse, wireframe) and on the layer and effect opacity boxes, Ctrl+click resets without the dot.

### Faster
- Exports are about 3.6 times faster (5 maps at 2048²: 3.0 s to 0.8 s). Infinite padding is worked out once per texture set instead of once per map. The files are byte for byte the same.
- Editing a layer low in a stack re-runs the masks of the layers above it only when something they read changed: up to 3 times faster opacity and visibility changes under smart materials. The result is the same, texel for texel.
- Big projects with many texture sets use much less memory (an 11-set 2048² project: 6.0 GB to 1.4 GB peak) and the first full composite is about twice as fast (issue #628). Layer caches are now one budget for all sets (RAM / 8, 1 to 4 GB, half for the selected set), identical flat tiles share memory, and tile geometry is built only when used.
- SubCraft puts much less load on the GPU and processor while it works or sits idle, so the rest of the desktop should stop lagging (issue #628): the 2D view converts its preview only when something changed, GPU jobs are kept to about one frame, the 3D view redraws only on change with TAA off, the Shelf stops asking for frames once its thumbnails are made, and compositing leaves a core free at lower priority.

### Fixed
- Brush channels you switched off came back on when you chose a Shelf brush that carries a material (Dirt Grunge, Rust Spatter and the like), or picked a material with Shift+click, so strokes could paint height or normals you had turned off (issue #618). Those brushes now bring their colours and values but leave your channel choices; switching a channel back on lets them paint it again.
- Paint across UDIM tiles: dragging a layer's opacity slider no longer adds an undo step per tick (it filled the history and pushed older steps out). Deleting, duplicating or hiding several layers, grouping, and moving layers up or down now happen on every tile, so the tiles' stacks stay alike instead of a deleted layer still rendering on the other tiles.
- Brush presets: spacing, angle, roundness, the jitters, pen pressure and the backface angle are now checked like the other brush values. A preset file holding an infinite value (1e39) made every stamp NaN, and a roundness of 0 flattened the footprint to nothing.
- Display Settings: Ctrl+click on a slider put it where you clicked instead of resetting it, and on a number field opened it for typing. Ctrl+click now only resets, for sliders, number fields, checkboxes and dropdowns. The Rendering mode rows (Bounces, samples, Max time, Denoise, Firefly filter, Ground shadow) and the Resolution row now also show the changed dot and can be reset one by one.

## 0.4.6 - 2026-11-21

### Added
- A SubCraft Discord server: Help → Discord server opens the invite, and an occasional card in the bottom-right corner offers it too. It shows a minute and a half into a session, from the third launch, and then every tenth launch until you join or pick "Don't show again". It waits while another window or a bake needs you.
- Display Settings: settings can go back to their defaults (issue #607). Reset all at the top of the panel puts every display setting back; the environment map and colour LUT you picked stay. To reset one setting, Ctrl+click it or right-click its name, and a dot before a setting's name marks the ones you changed.
- Painting normals: Properties → Paint now says when the layer's own Normal blend (Normal Map Detail by default, as in Substance Painter) lets the bumps of the layers below show through your strokes, with a "Cover the layers below" button that sets it to Normal (issue #611). The brush's Replace only mixes with what is already on the same layer.

### Fixed
- Environments: the studio lighting presets (Studio, Soft Studio and the others drawn as chrome balls) now turn with Shift + right drag and the Rotation slider, like HDR environments. Before, the rotation changed but the light didn't move (issue #610). Choosing a preset starts it at 0°, so its key light still comes over your shoulder.
- Paint across UDIM tiles: pack materials, textures, filters, imported smart materials and duplicated layers went onto one tile only. A drop on the model shows the tile under the cursor, so such a layer vanished from the Layers panel while it still rendered, survived deleting every layer, and came back with a later drop (issue #581). Every way of adding a layer now reaches every tile, and hiding a layer, its mask, its blending and Ctrl-drop's part filter follow on the other tiles. A layer that already holds painted pixels stays on its own tile.
- Crash reports: on macOS, a crash inside a window event (such as a redraw while resizing) ended with Rust's "panic in a function that cannot unwind", and the crash window and the bug report showed only that line instead of the actual error (issue #612). The report now names the original error and where it happened, and the abort is added to the same file.

## 0.4.5 - 2026-11-19

### Added
- Reimport mesh: Reassign Texture Sets. Project configuration lists every material of the reimported model with a Texture set choice, so a material renamed in the modelling program can continue its old texture set (layers, baked maps) instead of starting empty while the old set is kept without geometry. Choosing a set that another material had makes that one a new set, and the UV comparison and the suggested Preserve strokes setting follow the choice.
- Layers: a Search layers field under Channel filters the stack by layer name (any case). Matching layers show with the folders around them, opened even when collapsed; a folder whose name matches shows its whole content. Esc or the x clears it, and each texture set keeps its own search.
- Render: turntables also save `turntable.gif` next to the PNG frames, a looping 640 px animation of one turn in 4 seconds to share (Animated GIF, on by default; the frames keep full quality).
- File > Save as template: saves the open project's setup (channels of its texture sets, most common resolution, normal format, export preset, UDIM tiles) under a name. New Project lists it under Your templates in the Template list; picking it keeps the high poly and per-material resolutions chosen for the model. Layers are not part of a template, as in Painter.

### Faster
- The exact result after dragging a generator slider on a large texture set arrives about twice as fast while other programs keep the processor busy (4096² Dirt drag with 16 busy threads: 5.7 s to 2.7 s). Previews during the drag and an idle machine are unchanged.

### Fixed
- Help > Shortcuts: the projection manipulator keys (Q, W, E, R, T, Shift+W, + and -) were listed as having no equivalent; they work while a fill layer's 3D projection manipulator is shown.
- Compositing could hang for good the first time a Curvature generator with Medium or Coarse detail was evaluated.

## 0.4.4 - 2026-11-19

### Added
- Fill layers: Balance, Contrast and Invert on an image used in a channel (Roughness, Base Color, Height and the others, not normal maps), the same controls a procedural pattern has. They are saved with the project and change nothing at their defaults (#592, issue #591).
- Masks: Balance and Contrast on the Image effect, next to Invert, so a grunge or alpha image can be tightened or thresholded without adding a Levels effect (#599, issue #591).
- Fill layers: drag an alpha from the Assets panel onto a channel row (Roughness, Height, Base Color and the others, not normal maps) to use its picture as that channel's image, as textures already could (#595, issue #591).
- Assets panel: generators show a preview thumbnail, the generator alone in a mask on a cube, so you can tell them apart before dragging one onto a mask (#594, issue #591).
- Assets panel: a Grunges category under Textures with the built-in Dirt Grunge map (the one the Dirt and Edge wear generators break up with). Drag it onto a mask, a channel row of a fill layer, the model or a layer (#596, issue #591).

### Changed
- A texture dropped on a layer's mask thumbnail now goes into that mask as an image effect. It used to go into the active channel of the fill layer, which is what dropping it on a channel row does (#596).

### Faster
- Mesh maps baked at a lower resolution than the texture set (for example 1024 maps on a 4096 set) are read about 7 to 9 times faster, which speeds up every generator, mesh map fill and smart material that reads them. The result is unchanged, texel for texel (#598).

### Fixed
- Paint across UDIM tiles: once a material or layer had gone onto one tile only (with the option off), strokes and layer changes on the layers above it no longer reached the other tiles. Layers are now paired between tiles by name instead of by their position in the stack, so the layers both tiles have still line up (#597, issue #581).

## 0.4.3 - 2026-11-16

### Highlights
- **Stitch brushes**: Stitch Straight, Cross, Zigzag and Needle Holes tips that join into a line of stitches along a brush stroke or a pen path, with a raised cord profile in Height, and Brush > Alternate offset for every second stamp (#561, issue #553).
- **Eyedropper on every colour swatch**: every colour field uses SubCraft's colour picker, and its eyedropper samples anywhere in the SubCraft window, such as a reference image shown in it; this fixes the eyedropper on a fill layer's Base Color doing nothing (#577, issue #575).
- **Paint across UDIM tiles** (Texture Set Settings, UDIM projects): the tiles of a texture set work as one, like Painter's UDIM workflow. 3D strokes cross tile borders, and materials, smart materials dropped on the model and new layers go to every tile in one undo step; renaming or deleting a layer does it on every tile. Off by default, so existing projects behave as before (#588, issue #581).
- **Pen tool**: snap points to the model's vertices, edges and edge centres; a Snap angle setting (#578); select several points with a rectangle or Ctrl+A and move or delete them together (#563); Reverse path direction (#569); path display settings for paths, handles, tangents, normals and direction arrows, with other visible paths drawn thinner (#571); Delete, Ctrl+C and Ctrl+V on the hovered row of the Paths panel (#564).
- **Projection manipulator**: Q / W / E / R / + / - keys and Ctrl precision drag (#556), plane handles to move in two axes (#557), free rotation between the rings (#565), Local / World space with T (#567) and a Surface tool (Shift+W) that snaps a planar projection onto the model (#568).
- **Fill projection Mirror**: Mirror on X / Y / Z for a fill layer's 3D projection (#566), and a Symmetry button for fill layers in the contextual toolbar (#580).
- **2D view UV frame manipulator**: move, rotate and scale a fill layer's UV transform directly in the 2D view, with Mirror X / Y (#572).
- **Blender navigation for pens**: with 3D Navigation set to Blender, Alt+LMB stands in for the middle button, so Alt+drag orbits, Alt+Shift+drag pans and Alt+Ctrl+drag zooms (#584, issue #583).
- **ID map baking with several high-poly files**: a vertex colour set choice for each additional high-poly file, used by the ID map with the Vertex color source (#587, issue #366).

### Also added
- Ribbon path: Tiling mode None / Auto / Custom (#559), Stretch between offsets only with Start and End offset (#560), and Keep aspect ratio Ratio, Alignment and Remove clipped tiles (#562).
- Warp projection: a Reset menu (global, all vertices, selected) (#573) and an interactive split tool, with Esc to cancel (#574).
- Ctrl+drop of a material on a model with a baked ID map adds an automatic ID colour mask for the colour under the cursor (#555).
- Grayscale filter: custom Red / Green / Blue weights (#576).
- Export: GIF and WBMP file types (#558).
- Shelf: an auto-update menu in the bottom bar, with automatic updates, the update interval and a manual update (#579).

### Fixed
- GLB files with custom vertex attributes (for example Blender's `_EXPORT_`) failed to import (#585, issue #582).
- Linux: on Wayland the lower pen barrel button acts as the middle button, as on X11, so it pans instead of orbiting (#586, issue #82).
- The progress bar at the top of the 3D view no longer runs during every brush stroke (#586).

## 0.4.2 - 2026-11-15

### Highlights
- **Smart material pack defaults**: pack materials now carry their own normal strength, height strength and UV tiling, applied automatically when a material is used (normal 0.15, height 0.07, tiling 3 when a material does not set them); the Assets panel downloads the materials-v2 pack (#526).
- **Painter (pen) workspace layout**: a Pen panel with a colour wheel, big shortcut buttons and the brush settings, switchable from Window > Layout (#531).
- **Per-channel brush blending**: each channel of the brush material has its own blending mode, shown as "Blend: mode" in the dropdown (#544). Tool blending is greyed out when painting a mask, and a mask fill ignores it (#546).
- **Material Preview**: the brush material on a lit sphere in Properties; drag to turn the light around it (#527, #528).
- **Custom brush test stroke**: drag in the brush preview to try the brush along your own stroke (#529).
- **Anchors navigation**: click a reader to go to its layer, and a go-to button beside every anchor picker (#525).
- **Quick setup texture drop menu**: a texture dropped on the model asks which channel it fills (#524).
- **2D view Material display**: the lit material shaded flat in UV space, including Height relief (#515, #516).

### Also added
- Ambient Occlusion generators are smooth by default: a generator switched to another kind starts from that kind's look, with no breakup (#530).
- Settings: maximum number of history steps, 20 to 1000 (default 200) (#543), and simplified layer-stack thumbnails (#549).
- Help menu: Release notes, Documentation, Forums and Give feedback links (#540).
- Ctrl+Alt+drag scrolls the panel under the pointer, for pen tablets (#541).
- Brush cursor: the tip footprint (alpha shape, angle, roundness) in the 3D and 2D views (#518, #519), and a struck-through cursor with the reason where a stroke would be refused (#520, #521).
- Colour picker: Pick from the model takes the material's base colour under the next click (#523).
- Polygon Fill box tooltip with how many elements and triangles it will fill (#545).
- Window > Toolbars: Docks toggle and tools on the right edge (#547).
- The Assets panel refreshes automatically when library files change (#551).
- Symmetry: Intersection marks where the radial axis meets the surface (#552).
- Command line: `--version` / `-v`, `-?`, `--mesh-map <file>`, `--disable-version-checking` and `--split-by-udim` (#539, #548).
- The shortcut reference lists resume stroke, the layer content clipboard and Ctrl+drop material (#542).

### Faster
- Automatic UV unwrap up to 7.5x faster on meshes with many charts (#532).
- 2D view Material display about 10x faster while painting (#537).
- The ID colours panel no longer re-reads the whole ID map on every brush dab (#534).

### Fixed
- A brush stroke on a fill layer was wrongly shown as blocked (#522).
- The 2D view Material display missed tiles arriving right after a rebuild (#533).
- A cleared baked map stayed on the GPU (#535).
- Mesh-map thumbnails in the texture set list did not follow every map change (#536).
- The mask shown alone went black after a full GPU upload (#538).

## 0.4.1 - 2026-11-14

### Highlights
- **SubCraft Materials pack**: one-click download from the Assets panel, and pack materials can be dragged onto the model and into the layer stack (#494, #495, #496, #497).
- **Polygon Fill**: Polygon loop and Partial polygon loop selection modes (#500), the active texture set's wireframe while the tool is active (#501), box Hit-test and Shift+A for a temporary loop (#502), and a Blending mode and opacity (#510).
- **Shelf Generators**: a Generators type listing every generator; drag one into a mask or onto the model (#507, #511).
- **New filters**: Anisotropic Kuwahara (#498) and Quantize (#499).
- **Levels**: draggable input, midtone and output handles on the histogram (#505).
- **Baking**: Thickness baker Min occluder distance, Spread angle and Distribution (#489); Position baker None normalization and Normalization scale (#504).

### Also added
- Images dragged from the OS onto the layer stack become layers (#503).
- Shelf items can be dropped between effect rows in a mask or effect stack (#456).
- Settings > General: "Only display the selected material when painting" (#506).
- The View dropdown has a Mask entry for the selected layer's mask (#508).
- Ctrl+6 selects the Clone tool with an absolute source (#509).

## 0.4.0 - 2026-11-14

### Highlights
- **Default layout like Painter**: the 3D and 2D views side by side, with the 2D view narrower (#462).
- **Projection tool**: material projected over the view with an S+drag transform (#470, #476, #477).
- **Colour profiles**: a viewport LUT, white point and profile name, and LUTs in Import resources (#464, #475, #478).
- **Smart materials library**: a shelf library that loads a materials pack folder with thumbnails and applies a material as a fill layer (#480).
- **Save as copy** (#450) and Project configuration with Reimport mesh (#422).
- **Painting by part, UV island or object**: geometry mask reload and 2D-view improvements (#452, #460, #463).
- **Export**: Dilation + transparent padding (#458), resizable list column (#423).
- **Baking**: File ID source (#448) and more bake settings (#453).
- **MCP server**: ten robustness fixes (#473, #474).

### Fixed
- **Camera clipping** after panning and rotating (#472, issue #446).
- **Black lines on baked ID maps** at open edges (#471, issue #466).
- Theme fixes, culling on scaled meshes, Warp axis changes, text and path layers pasted across resolutions, brush preset validation, the pen tool, and stamp tip reuse (#479, #481 to #488).
### Also added
- Export: the "Dilation + transparent" padding mode: islands grow by the dilation distance and the rest of the gutter is transparent. Painter presets using it now import as is.

## 0.3.9 - 2026-11-14

### Highlights
- **MCP server** (`apps/subcraft-mcp`): AI agents can texture models with SubCraft's engine without the app's window open, continuing #92 by @himsssss (#406).
- **Themes**: Dark, Light and Painter-style in Settings > General (#407, #430, #431).
- **Linux pen tablets**: native Wayland tablet input with clicks and pressure, and X11 pressure (#398, issue #82).
- **3D feedback for painting by part, UV island or object**: excluded geometry is greyed out, the hovered part is highlighted, and Polygon Fill previews in 3D (#420).
- **Fill projection manipulator**: move, rotate and scale projections in the 3D view (#415).
- **Brush**: Stamps Blending (#409), hold A to continue the previous stroke (#419), brush preview styles and pen pressure curves (#274).
- **Paths**: the pen tool in the 3D view (#425), erase and smudge along a path (#411).
- **Layers**: the instance list in Properties and making instances independent (#369), a ghost mask slot while dragging (#410).
- **Baking**: settings, the ID-map vertex colour set and several GLB vertex colour sets are saved with the project (#403, #408, #404), the neutral material is shaded by the baked maps (#414), and the bake overlay comes back on re-entry (#399) and follows Average normals (#440).
- **Saved with the project**: the viewport camera (#402) and the export folder (#401).
- **Also**: Blur Slope filter (#421), environment map mini-shelf (#405), Pause engine computation with Shift+Esc (#395), absolute focus distance (#397), imported cameras keep their roll (#412), export template menu and colour spaces (#314, #372, #413, #423).
- **Faster**: large brushes on 4K projects no longer stall (#437).

### Added
- **"Document channels + Normal + AO (With Alpha)"** output template, like Painter's: every document
  channel as its own file, Base Color with the opacity as its alpha.
- **Resizable list column** in the Export window's Settings tab, like Painter's: drag the divider beside
  Global settings and the texture sets.
- **Colour space per file** in the Export window's list of maps, like Painter's: sRGB, Linear (float files)
  or Raw (data such as normals and roughness).
- **Output templates list** in the Output templates tab's left column, like Painter's: right-click a
  template for Rename…, Duplicate and Delete (built-ins can only be duplicated), double-click a user
  preset to rename it. A Rename… button sits beside New, Duplicate and Delete.

### Fixed
- **The export folder is saved with the project** (#322). It used to reset to the default each time the
  project was opened. It is stored relative to the project file when it is inside the project's folder,
  so a moved project folder keeps its export folder, and absolute otherwise. `--export-path` stays the
  default for projects without one.

## 0.3.8 - 2026-11-13

### Added
- **`--export-path <folder>`** launch argument, like Painter's: the Export window's default output folder
  (a project's own saved export folder still wins).
- **Export flattened / Export mask** from the layer stack, like Painter: right-click a layer or folder (or a
  multi-selection) to write it on its own, one file per channel (`$textureSet_$layerName_$srcMap`, height and
  normal as EXR, 1 texel of padding), or its mask as a gray image.
- **Converted maps** in the preset editor, like Painter's: Diffuse, Specular, Reflection, Glossiness,
  Glossiness squared, Mixed AO, f0 and 1/ior, computed from the metal / roughness channels. Painter
  presets that use them import without losing those maps.
- **Export window tabs**, like Painter: Settings, Output templates (the preset list and editor) and List of
  exports (files written per texture set, and the messages; Export switches to it). Settings lists Global
  settings and each texture set: a texture set can have its own file type, bit depth, size and padding.
  The bottom row has Reset all, Cancel (closes without keeping the changes), Save settings (stores the
  export settings in the project) and Export.
- **Template editor like Painter's**: Gray / RGB / R+G+B / RGB+A / R+G+B+A buttons create maps with those
  channel slots; drag a map from the Input maps, Converted maps or Mesh maps lists onto a slot and pick
  RGB, R, G, B or Gray. File names take `$project`, `$sceneMaterial` and `$colorSpace` (a `$` button
  inserts any keyword), `/` makes sub-folders and a part in parentheses such as `(.$udim)` is left out
  when its keyword is empty. On the Settings tab a texture set's maps can each have their own file type
  and bit depth.
- **About 25 more built-in export templates** with Painter's names: Blender, Arnold, Corona, CryEngine 3,
  Amazon Lumberyard, Keyshot, Lens Studio, Maxwell, Redshift, Renderman, Shade 3D, Spark AR, V-Ray, Unity
  HDRP / URP Specular, PBR Specular Glossiness (converted), Roblox MaterialVariant, glTF + displacement,
  Mesh Maps and Document channels + Normal + AO.
- **Netpbm export file types**, like Painter: PBM (1-bit), PGM (gray, 8 or 16-bit), PPM (RGB, 8 or 16-bit)
  and PFM (32-bit float). These files have no alpha: a map with four components keeps its own file type
  when the window picks one of them.
- **File > Export mesh**, like Painter's: the mesh alone as OBJ, glTF, GLB or USDA, either as modelled or
  with displacement: subdivide 0 to 4 times, push the vertices out by the Height channel and optionally
  recompute the normals.
- **Invert zoom** (Settings > General): one wheel direction for the 3D and 2D views (#223). Settings > General also has camera rotation, zoom and wheel speeds, a background gradient, world axes and the UV scale (#210, #306).
- **Path tools** like Painter's: filled paths, the brush tip along a path, ribbon paths, and a Paths panel (#300, #375, #324).
- **Warp projection** with an editable grid (#293).
- **Layer instancing**: instance layers, Paste as instance, and instances across texture sets with an Instantiate dialog (#316, #327).
- **22 more channel types**: coat, sheen, anisotropy, scattering and more (#326); add several channels at once (#368).
- **Symmetry**: display and manipulator, mirror planes, cursors, and L to switch it on and off (#247, #264, #262, #363).
- **Viewport**: order-independent transparency (#334), temporal anti-aliasing (#294), raster shadows and the Specular level channel (#234), display-mode and viewport-mode dropdowns (#365), Normal + Height display (#374), lens distortion, auto-focus and more viewer extras (#249), grid unit read-out (#391), swapping views while one is undocked (#392).
- **2D view**: zoom on the cursor, Alt+RMB zoom, rotate the texture with Alt+LMB (#273, #376); Polygon Fill highlights the element under the cursor (#310); overlays follow the channel component (#305).
- **Fill projections**: 3D offset, rotation and scale with Shape crop, and backface culling (#312, #371).
- **Masks**: mask menu entries and smart masks (#304), quick mask tint in 3D (#260).
- **Baking**: per-map baker settings (#298), and bake overlays for the cage surface and missing UV seams (#367, #362).
- **Assets and libraries**: Import resources window and libraries (#213), Assets panel query syntax, breadcrumbs and saved searches (#211); mesh-map slots (#271).
- **Filters and generators**: Gradient Curve, Bevel Smooth, Directional Distance (#272); UV Border Distance, UV Checker, UV Texel Density (#235); brush Position Jitter Axis (#308).
- **Log window** with General and Assets messages and Help > Export log (#377).

### Changed
- **Faster**: single-channel edits only recompute that channel (2-3.6x faster at 4K, #318, #360); each layer's content and mask are cached (1.4-2x faster edits in deep stacks, #296); projects open faster by decoding on all cores (1.8 s to 0.5 s on a 4K project, #378); the Scratches pattern is 1.6-3.5x faster (#379).

### Fixed
- About 60 fixes from two review and testing rounds: undo steps, instances and geometry masks, export formats and sizes, TAA restarts, 2D smudge with symmetry, quick mask, pen paths, the Assets panel and libraries, and settings that were not checked when a project loads.

## 0.3.7 - 2026-11-13

### Added
- **Paint or fill a part, a UV island or the whole object**, like Painter: Polygon Fill on fill layers (triangle, polygon, mesh, UV island, box selection), the geometry mask and Alt+H to hide excluded geometry (#200).
- **Paint directly in the 2D view**: every paint tool works there like in 3D, including smudge, clone, picker, stencil, symmetry and the mouse gestures (#199).
- **Transparent textures** (issue #145): an Opacity channel, transparent texture sets, alpha in the viewport, and RGBA Base Color plus an Opacity map on export (#198).
- **Right-click Properties popup** in the viewport, curvature modes and detail sizes, and box selection for polygon fill (#131).
- **Baked map import**: bring in your own baked mesh maps, curvature from the normal map, a ray-miss heatmap and an ID colour editor (#137). ID map colours can come from vertex colour, material colour, mesh ID or submesh (#230, issue #117).
- **Painter .spp projects in File > Open**, as a reconstruction: the layers are rebuilt, the original file is not changed (#191).
- **Editable shortcut editor** (Settings > Shortcuts) (#209).
- **Shader Settings panel** with shader instances (#207), and Rendering mode settings: min samples, time limit, firefly switch, resolution override, save render (#193).
- **Cameras**: import cameras from the mesh file, a camera menu with the default camera, free camera rotation, and a highlight on the texture set under the cursor (#217, #258). 3D view overlays: axis indicator, straight-line preview, lazy mouse ring (#261). Symmetry cursors (#262).
- **Texture sets**: channel rows and sixteen user channels (#197).
- **Layers**: mask actions and the mask view (#220), multi-channel filters and Passthrough layers (#208), flatten and layer export (#219), Ctrl-drop with a mask, smart masks as layers, pasted layers renamed (#229), layer row and blending polish (#177).
- **Generators and filters**: generators on layer content and a Random seed button (#204), custom grunge images and Gradient Dynamic (#205), Compare Mask, Levels with histogram, Color Selection (#201), 3D Distance, 3D Linear Gradient, UV Random Color, Grayscale Conversion (#203), Height Adjust, FXAA, Drop Shadow, Glow, Bevel and Mask Outline options (#202).
- **Fill projections**: spherical and cylindrical, and symmetry on fills (#228). Symmetry and Lazy mouse buttons and Spacing on the brush bar (#227).
- **More export file types and bit depths**, like Painter: BMP, Radiance HDR, lossless WebP and 16-bit
  (half) float EXR. File type and bit depth are now two menus; the bit depth menu only lists what the
  file type stores and offers **8-bit + dithering**, which turns banding in smooth gradients into fine
  noise.
- **Export padding modes** Dilation + background color (the gutter beyond the dilation distance gets
  each map's default: flat normal, white occlusion...) and Dilation + diffusion (a smooth blend of the
  surrounding islands). The dilation distance defaults to 16 and goes up to 256.
- **Size menu** in Export Textures: write every map at 128 to 8192, or at each texture set's size.

### Changed
- **Faster painting on big projects**: brush stamping runs on its own pool (4-5x faster on a 4K project with a 300 px brush, stalls gone) (#256); catching up after a stroke is about 2x faster (#259).

### Fixed
- Menu bar readable with a light system theme (issue #206, #221).
- Export: the alpha of a colour channel is no longer sRGB-encoded (#238); packed HDR maps keep their format (#239); 16-bit float TIFF and half-float EXR fixes (#240); gray+alpha in JPEG and TIFF (#231); a preset with problems writes nothing (#253); OBJ/MTL material slots with the same name stay separate (#226).
- Atomic file writes with retries on Windows (#233). Deeply nested USD files are refused instead of crashing (#224).
- Painting under a Passthrough filter refreshes every tile it reaches (#243); Color Correct keeps values above 1 (#250); duplicated mask effects and anchor references fixed (#236, #246, #252); Mask Outline follows the resolution scale (#254).
- Device loss during start-up stops drawing instead of crashing (#195); hidden texture sets no longer take picks; Shift+Insert pastes layers (#196); PhotoCraft no longer writes into text and path layers (#225); shortcut and session fixes (#242, #251, #255, #241, #237, #244).

## 0.3.6 - 2026-11-12

### Added
- **Orbit around the point under the cursor** (issue #115). Alt+LMB / RMB drag orbits around the point of
  the model under the cursor (Preferences: "Orbit around the point under the cursor", on by default; `F`
  forgets the point). Also Painter's mouse gestures: Alt+Shift+LMB orbits in 90 degree steps,
  Ctrl+Shift+click draws a straight line from the last stroke point snapped to 5 degrees, Ctrl+MMB sets the
  depth of field focus, Ctrl+Alt+RMB selects the texture set under the cursor, V + click sets the clone
  source.
- **Painter's menu bar**: File, Edit, Mode, Window, Viewport, Plugins and Help in Painter's order, with view
  layouts (3D | 2D, 3D only, 2D only, Swap), Painting / Bake / Rendering modes (F9 / F8 / F10) and Painter's
  display keys.

### Changed
- **Faster edits low in large layer stacks**: the per-tile field cache keeps every procedural field of a big
  stack (an edit at the bottom of a 40-layer 4K stack: about 15 s to 7 s).

### Fixed
- **Graphics driver resets on integrated GPUs at start-up** (issue #119). GPU compositing is split into short,
  timed submissions so one never runs long enough to trip the Windows watchdog. Integrated GPUs get a smaller
  memory budget (no 4x MSAA, a 128 MB compositing tile pool, environment maps up to 1024 px); set
  `SUBCRAFT_FULL_GPU_MEMORY=1` to turn this off. A lost graphics device no longer crashes the app.
- **Clone** with no source set no longer leaves an empty layer behind; Clone and Smudge in the 2D view no
  longer paint plain strokes; Delete, Ctrl+Z and other shortcuts no longer act behind modal windows.
- **Transform filter** on a flat layer is computed per tile; tri-planar weights no longer pop at high Hardness.
- **Brush block** no longer rewrites stored values (jitter, spacing) just by being shown; a stencil tiled on
  one axis no longer bleeds the opposite edge; a tiny stencil scale in a preset no longer hangs; renaming a
  preset no longer adds a number.

## 0.3.5 - 2026-11-12

### Added
- **Export preset editor.** Export Textures has a preset menu with New, Duplicate, Delete, Import and
  Export, and a Preset editor: per output map a file name pattern (`$mesh`, `$textureSet`, `$udim`,
  `$suffix`), format (PNG, TGA, EXR, TIFF, JPEG) and bit depth (8 / 16 / 32-bit float where the format
  allows), channel packing per R/G/B/A slot (any channel and component, grayscale, normal, height,
  baked mesh map or a constant, with invert), and padding, size and normal-format overrides per map
  or per preset. Presets are saved in the user library (`export-presets`) and can be exported and
  imported as JSON; Substance 3D Painter export presets (`.spexp` / export JSON) can be imported.
  Built-in templates stay read-only and write exactly the same files as before.
- **TIFF export** at 8, 16 and 32-bit float.
- **Brush colour picker** (issue #141). Clicking the brush's Base Color or Emissive swatch opens a picker with a
  hue ring around a saturation/value square, R/G/B and H/S/V sliders, a hex field (`#RRGGBB`, `RRGGBB` or `#RGB`;
  pasting a code applies it), old/new swatches (click Old to go back) and the last 12 colours picked, kept in
  the preferences. Changes apply to the brush at once. Colours stay linear; HSV, RGB numbers and hex are sRGB.
- **Brush block in Properties** (Painter parity). Paint tool Properties follow Painter's order: Brush, Alpha,
  Stencil, Material. Size and Flow have pen pressure toggles (with a Minimum row), plus Stroke opacity,
  Spacing, Angle, Follow Path, four 0-1 jitters with pressure toggles, Alignment, Backface Culling and
  Size Space (Object / Viewport / Texture). The Alpha slot has a thumbnail, a searchable mini browser and
  accepts alphas dropped from the Shelf.
- **Stencil, eraser and clone options.** Stencil tiling (horizontal, vertical, both), Shift + S + drag snaps
  the rotation to 90 degrees, a Reset button, stencil opacity and Hide stencil when painting. The eraser
  erases only the enabled channels. Clone has a Relative / Absolute source mode.
- **Tool, brush and material presets** from a right-click in Properties or the Presets block. A tool preset
  switches to its tool. The Shelf preset menu has Update from current tool, Rename, Duplicate, Favorites
  (listed first with a star) and Delete. Older presets still load.
- **Fill projection options**: Filtering (Bilinear HQ, Bilinear Sharp, Nearest), UV Wrap, Shape crop for 3D
  projections, and a 0-1 tri-planar Hardness in place of Sharpness (old projects keep their look).
- **More Standard filters**: Smoothstep, Threshold modes, Blur and Histogram Shift wrap, HSL Perceptive mode,
  Contrast Luminosity, Color Correct (shadows, midtones, highlights), Transform and Mirror.
- **Mask Editor generator** with global Invert, Blur, Balance and Contrast, and Texture, Texture 2, Ambient
  Occlusion, Curvature, World Space Normal, Position Gradient and Thickness groups, each with its own opacity.
- **Display Settings panel** (View > Display settings): Environment, Camera, Post effects, Render and
  Visualization in Painter's order, saved with the project. Opening a project never marks it modified.
- **Environment and camera**: backdrop opacity and blur, exposure in EV, World or Local alignment, drag an
  environment onto the 3D view, field of view with a focal-length readout, Ctrl+MMB sets the focus
  distance, F9 returns from rendering to painting.
- **Post effects**: master and per-effect switches, more tone mapping functions with Gamma and Mapping
  Factor, bloom falloff, Painter's 13 glare shapes, lens flare, chromatic aberration, vignette, sharpen,
  film grain and colour correction.
- **Viewport visualisation**: solo view of any channel, channel display options (no lighting, HDR scale,
  signed colours, components), anisotropic filtering and MipMap bias, grid plane, colour and opacity, and
  a camera frame with aspect presets.

### Fixed
- **Typing into a slider's number box** (issue #140). The box no longer rewrites the number while you type
  (typing `.25` used to give `0.52`). The text stays as typed until Enter or clicking away; Escape reverts.
  `.25`, `-.5`, `25`, `1e-2` and a decimal comma (`0,25`) are understood. Applies to all property sliders and
  the brush bar's number boxes.
- **Many crash and bug fixes found by testing:**
  - A lost GPU device copies unsaved work to the recovery folder and stops drawing instead of crashing
    (issue #119); older recovery copies are no longer offered for a newer file.
  - Render export, the GPU compositor and extra GPU devices no longer panic on GPU failures or a poisoned lock.
  - Corrupt Painter `.spp` files give an error instead of a crash.
  - Import: non-ASCII texture set names, deeply nested USD, STL / PLY edge cases, huge UVs and out-of-range
    submeshes no longer crash; mesh reload no longer strands or erases paint.
  - Export: texture sets can no longer overwrite each other's files, nothing is exported into the working
    directory, the JPEG override keeps packed alpha, and USD material slots with the same name stay separate.
  - Painting: brush strokes no longer land on a text layer, nested passthrough folders, Edge Detect, mirror
    symmetry and pen-pressure spacing are fixed, and a polygon fill with a normal-stamp brush fills a flat normal.
  - Saving keeps resources that only exist as pixels; projects with folder anchors or NaN values open again.
  - Ctrl+V pastes layers even when the clipboard held no text; Ctrl+click deselect no longer sets up Delete on the
    wrong layer; the content effect Name field accepts typing; panels follow the open session.
  - One unknown preference no longer resets all preferences; no validation error every frame with MSAA off.
  - PhotoCraft: a save during a brush stroke waits for the stroke to end.
- **Clear start-up message on Linux** when window libraries are missing or there is no display, instead of
  "update your graphics driver".

## 0.3.4

### Added
- **Anchor points**, like Substance Painter. Add › Anchor Point on a layer's content or mask captures that
  stack at that point. Layers above can read it: a fill channel's source (Anchor), an Anchor Reference mask
  effect (with optional Levels), or a generator's input image in place of its baked map. Pick the anchor and,
  for content anchors, the channel. References only read anchors below them; a missing, misplaced or
  circular reference is shown with a warning on the layer row and in Properties and changes nothing.
  Duplicates and pasted masks read their own copied anchors. Works with GPU compositing. Projects use schema
  17 (older projects open unchanged; older SubCraft refuses the new files instead of losing anchors).
- **`.spp` import keeps anchors live**: Painter anchor points become anchor points, and mask and fill
  references stay linked to them, instead of being baked into fixed rasters.

### Fixed
- **Pen tablet clicks on Linux Wayland** (issue #82). On Wayland compositors that do not emulate a
  mouse for tablet tools (Niri and some wlroots compositors), a pen moved the cursor but SubCraft
  received no clicks at all. The new `--x11` option (or `SUBCRAFT_X11=1`) runs SubCraft under
  XWayland, where the pen works as a pointer. It is only used when an X server is reachable, and the
  start-up log now says which display backend is in use.
- **OBJ and glTF import no longer crash** on files where only some corners have UVs or normals (for example DAZ Studio OBJs).
- **glTF import ignores texture files.** A `.gltf` shared without its textures, or with differently-cased file names on Linux and macOS, now imports its geometry instead of failing.
- **A quick pen tap** paints with the tap's pressure instead of full pressure, which could leave a big spot.
- **Saving refuses a project that is too large to open again** (over 1 GiB per entry) and says so, instead of writing a file that then fails to open.
- **Start-up no longer aborts** when a command-line argument is not valid UTF-8, and the user library works on systems without a Documents folder.

## 0.3.3

### Fixed
- **Repeated graphics resets on some integrated GPUs** (issue #119). When the graphics card stops
  responding (a driver reset: the screen goes dark for a moment), the next start now opens in safe
  mode and turns GPU compositing and GPU baking off, so it doesn't happen again on every start. Turn
  them back on in Preferences after a driver update.

## 0.3.2

### Fixed
- **Crash "map accumulators: BufferAsyncError" while baking** (issue #119). When the GPU failed to
  hand back bake, composite or path-tracer results (for example after a driver reset), SubCraft
  stopped with an error. It now logs the failure and finishes the bake and the layer composite on
  the processor instead.

## 0.3.1

### Fixed
- **Crash a few seconds after start-up on some Windows machines** (issue #98). GPU compositing and
  GPU baking created their own graphics instance with every API enabled, so a window running on DX12
  still started the Vulkan loader and its implicit layers (for example the GOG Galaxy overlay). They
  now use the window's API and adapter only.

## 0.3.0

### Added
- **Brush preview.** Picking a brush tip, preset, starter alpha, normal map or height map in the Shelf
  makes it the active brush right away and shows a BRUSH card in Properties with the name, tip and a
  preview stamp and stroke. The chosen tile gets a highlight.
- **Ambient Occlusion generator**: smooth by default (Balance 0.53, Contrast 0, no breakup, Pattern size 12.5%). Raw mesh-map
  generators also start smooth.
- **Frameless window.** SubCraft draws its own minimize, maximize and close buttons next to Export; drag
  the empty header to move the window, double-click to maximize, drag the edges to resize. Set
  `SUBCRAFT_NATIVE_TITLE_BAR=1` for the normal OS frame.
- **Texture set size** can be changed from the Texture Set List (128 to 4096, undoable).
- **Shift+right-drag** rotates the environment, as in Painter. Turning only the key light is now
  Shift+middle-drag.

### Changed
- **Generators like Substance Painter.** New Dirt and Edge wear generators break up with a real grayscale
  grunge texture (bundled, seamless, CC0) instead of stylized speckles, with Painter's defaults and control
  names (Dirt Level / Contrast, Wear Level / Contrast, Grunge Amount, Edges Masking, Ambient Occlusion
  Masking, Curvature Weight, Edges Smoothness). Edge wear keeps the edge itself worn and chips the band
  behind it. Older projects keep their exact look.
- **Smart-material dirt.** Every Dirt generator on the smart-material shelf, and every newly added Dirt
  generator, uses Painter-style settings (Dirt Level 0.75, Dirt Contrast 0.39, Grunge Amount 0.52, Pattern
  size 16%, grunge map on). Smart materials with a Dirt or Grime layer get an "Ambient Occlusion" layer just
  below it: a dark, slightly rougher fill at 60% layer opacity, masked by an Ambient Occlusion generator.
- **Generator sliders on 4K sets** update while you drag instead of waiting for you to stop, and the
  procedural noise cache no longer thrashes (it was recomputing the noise on every step).
- **Normal-map brushes** switch instantly: the thumbnail is the stamp at once and the full-size image
  follows a moment later.
- **Faster compositing, noise, image fills and brush strokes**, roughly 1.5x to 3x depending on the
  stack, with identical output (checked texel for texel against the old code).
- **Startup defaults**: the Shelf opens on Smart Materials, the environment is Glasshouse Morning with the
  sun in front of the camera, the Assets column is narrower, panel greys are closer to Painter's, and the
  brush, eraser, fill, clone and smudge icons are no longer repeated in the 3D view toolbar.
- Fixed the language picker for Korean and Traditional Chinese.

## 0.2.5 — release candidate

Test status for this candidate is recorded in `docs/progress.md`; items marked "untested" were not
run by hand.

### Added
- **Painter-style layout** (default): Assets shelf with category icons, search and a bottom toolbar on
  the left; 3D view in the centre; Texture Set List, Layers, Texture Set Settings and a
  context-sensitive Properties panel on the right. Painter Fill / Material properties, mesh-map
  capture flags. View menu: side-by-side 3D | 2D split.
- **Default model SubCraft_base** (bundled FBX, imported from memory) with the **Dusty Plastic** smart
  material already applied; the default texture resolution is now **2048**.
- **Languages**: Korean and Traditional Chinese, a language preference and CJK font fallback.
- **Text tool**: Aa entry point, composer window (Ctrl+Shift+T), on-model move / scale / rotate handle,
  drag coalesced into one undo step; shelf drops highlight and explain; Alt applies shelf items in place.
- **Depth of field** in the 3D view (off by default; display and renders only, never exported textures).
- **Generators**: Painter-style edges masking, AO masking, curvature weight, smoothness, grunge scale,
  fine grain control and breakup noise offset; new Dirt and Edges generators start with chipped /
  speckled defaults (older projects keep their look). Contact sheets in `docs/generators/`.
- **World-space blur** for paint layers.
- **Painter keymap preset**, shortcut cheat sheet, mouse gestures and a viewport hint overlay.
- **Compatibility**: safe mode, GPU capability checks, device-lost handling, atomic exports, copyable
  diagnostics and fatal-error dialogs (`docs/compatibility.md`).
- **Bake log** with per-map timing and warnings, copyable from the Bake window.
- **Content**: 30 more normal maps and 4 alpha brushes in the starter pack; a separate Normal Maps shelf tab.
- **Normal-map brush**: paint a normal map or height texture from the shelf as a stamp brush (whiteout
  blend, per-stamp slope accumulation, optional tiled mode) with a NORMAL MAP BRUSH panel and live
  preview. Not tried with a real pen or tablet.
- **Micro effect on generators**: a generator's mask can also write relief into the Normal / Height
  channels of the layers below (amount, Raise / Carve direction, optional "grain follows generator").
  Saved in the project; older projects are unchanged.
- **Smoother AO, sharper mesh maps**: AO and thickness bakes get a 3x3 smoothing of covered texels,
  mesh maps below the texture set resolution are sampled bilinearly, and generator grain now fades in
  with Breakup (Breakup 0 is exactly smooth).
- **High-poly alignment and a redesigned Bake window**: offset, scale, rotation, centring and auto-fit
  for the high-poly source, drawn as a blue transparent overlay on the low poly; the Bake window is
  now organised in cards (Models, placement, maps) with per-map live progress, a collapsed details
  section and a size that defaults to the texture set resolution.
- **Support link**: a donate button in the README and a donate link in the repository funding file.
- **18-material PBR pack** (Black Basalt, Travertine, Terrazzo, Cobblestone, Cracked Asphalt, Dry Mud,
  Desert Sand, Mossy Stone, Tree Bark, Cork, Bamboo Flooring, Woven Linen, Worn Leather, Industrial
  Rubber, Brushed Aluminum, Oxidized Copper, Galvanized Steel, Hex Armor): textured color / roughness /
  metallic / normal / height / AO materials, each also a smart material with wear and dirt layers.
  Where a name was already taken the smart material is called "... PBR".
- **Shelf**: a Filters tab (click adds a filter to the selected layer or swaps the selected filter);
  clicking a material swaps the selected fill layer's material (Alt+click replaces in place, drag adds
  a layer); import Painter smart materials (`.spsm`); model files can be dropped anywhere on the window.
- **Layers and tools**: Ctrl+A selects all layers, Delete / Ctrl+D act on all selected layers; fill layers
  show a map slot per channel and accept dropped image files; the brush always paints (it adds a paint
  layer above a selected fill layer or folder); the path tool rasterizes the whole path at once;
  View > Mesh maps shows any baked map raw on the model; Shift+RMB / Shift+MMB drag turns the light /
  environment.
- Commands to remove a texture-set channel and change its format exist in the app; the Texture Set
  Settings panel does not use them yet.

### Changed
- **New logo** (white hexagonal S ribbon with a four-point star on orange) and a slightly warmer
  charcoal interface (lightness unchanged).
- **Closer to Substance Painter's look**: Painter's grey levels (panel bodies lighter than the #2b2b2b
  strips, brighter text) with the warm tint kept, hairlines between list rows and a narrower Assets column.
- The language picker in Preferences shows 한국어 and 繁體中文 correctly while the interface is in English
  (the CJK fonts load while Preferences is open, not only for the active language).
- **Frameless window**: SubCraft draws its own title bar with minimize, maximize / restore and close
  beside Export; drag the top bar to move (double-click maximizes), resize from any edge or corner.
  `SUBCRAFT_NATIVE_TITLE_BAR=1` brings back the OS frame.
- **Startup**: the Glasshouse Morning environment, turned so the key light comes from the front and
  above; the Assets shelf always opens on Smart Materials.
- **Shift+RMB drag rotates the environment** (as in Painter; listed in the hint overlay, shortcuts window
  and keymap). Turning only the key light moved to Shift+MMB.
- The Brush / Eraser / Fill / Clone / Smudge icons left the 3D view toolbar (they are in the tool rail).
- The **texture set size in the Texture Set List** is a dropdown (128 to 4096) that resizes the set, with undo.
- Shelf previews render with a preview-only tiling boost, at higher resolution, off the UI thread.
- 13 built-in smart materials were removed, and later also Muddy Leather, Dirty Rubber, Sandstone, Worn Leather and Old Wood; "Mossy Bricks" is now "Bricks" without moss and "Worn Brown Leather" is "Brown Leather".
- README rewritten with new screenshots; a Support link was added.

### Fixed
- Pen strokes: stamps along every pointer position of a frame (fewer gaps on fast strokes).
- Directional / cavity / edge generator breakup is continuous across UV seams.
- Text composer window layout (value boxes fully visible); stale or untranslated UI strings.

### Performance
- **Pen lag**: expensive strokes (large brush, large texture) use a live preview that applies every
  2nd-3rd stamp and the rest exactly on pen lift; per-stroke raster cache and unchanged-tile skip.
  At 4096 the work while drawing dropped about 2.5-3x with a 0.15-0.25 s pause on release.
- Generators: the slow 12-16 s recomposite at 2048 seen in an example harness was the harness using the
  system heap; the app uses mimalloc and takes roughly 0.13-0.5 s (single PC, indicative).

### Known issues
- Pen strokes with very large brushes (e.g. 300 px) at 4096 are faster but still not 60 fps
  (about 17 ms per stamp on the processor); tablet-driver behaviour was not reproduced.
- Generator timing figures come from one machine; stacks dominated by blur-type filters or procedural
  noise are not helped by the GPU compositor, and a 4096 cold composite takes over a second.
- Texture Set Settings has read-only fields: description, shader instance, channel format and channel
  remove, and non-square sizes. Filtering and UV Wrap on Fill layers are shown disabled.
- The Korean and Traditional Chinese translations are machine-drafted and need native-speaker review.
- The layout is a close but not exact match of Substance Painter; the lock toggle uses a check/x glyph.
- Linux and macOS builds of this candidate were not produced or tested on the release machine.
- The normal-map brush, Micro effect, smoother AO / sharper mesh maps and high-poly alignment were
  verified by unit / integration tests and scripted captures; none were exercised by hand with a mouse
  or pen, and the Bake window redesign was not compared against real production models.

## 0.2.1 — 2026-11-04

### New
- **Blender-style 3D navigation** (Preferences, "3D navigation"): orbit, pan and zoom like
  Blender, with continuous mouse takeover while navigating. The Painter scheme stays the default.
- **Export the current 2D view** as a texture ("2D View" export template).
- **Scene export** (OBJ + MTL, glTF, GLB, USDA), Roblox and Sketchfab export presets, a render
  size multiplier and a transparent-background option.
- **Text tool**: text layers with bidirectional text and shaping, embedded fonts and
  resolution-independent rasterization; mesh reload keeps them.
- **Automatic UV unwrapping** (File, Auto UV unwrap) for models without UVs, and **PLY and STL
  mesh import**.
- **GPU layer compositing** (Preferences, "Use GPU for compositing"): on by default for texture
  sets of 2048 x 2048 and larger. On a 4096 x 4096 paint stack a layer toggle took 0.5 s instead
  of 1.8 s and an opacity edit 0.5 s instead of 1.1 s (RTX 4060). Smaller sets, sets with
  blur-type filters, procedural-heavy stacks and small edits stay on the processor, which is also
  the fallback if the graphics card fails.
- **3D view**: wireframe overlay with color and opacity, baked normal view modes, camera import
  and bookmarks.
- **Layers**: copy and paste layers and effects, multi-select, texture set rename and hide,
  a per-layer result cache for faster edits, and a safer unsaved-changes prompt.
- **Eleven more filters** (Grayscale, Invert, Posterize, Histogram Shift, Color Balance, Replace
  Color, Normal Invert, Edge Detect, Glow, Directional Warp, Mosaic), a procedural scratch
  generator, and four more smart masks.
- **Smart materials**: import and export `.scsmart` files and PBR texture folders.

### Fixed
- Start-up on machines with more than one graphics card: SubCraft now probes adapters in a
  separate process, remembers what worked, falls back to another adapter and writes a start-up log
  (issue #83; not yet confirmed by the reporter).
- Pen and touch contact is mapped to a primary press before reaching the interface, with
  `SUBCRAFT_INPUT_LOG=1` for diagnostics (issue #82; tablet clicks on Linux Wayland not yet
  confirmed on real hardware).
- The top bar no longer overflows in narrow windows.
- Painter import pads solved textures outside the UV islands from the nearest island texel.

## 0.2.0 — 2026-11-02

### New
- **Open Substance Painter `.spp` projects**: model, baked maps and channel textures, and the
  layer stack rebuilt as SubCraft layers behind a quality gate (background job with progress and
  cancel). Roughness micro grain, normals, masks, placed images and 2D-view strokes are rebuilt.
  `.sbsar` archives can be read. Text labels and stencil sheets are not rebuilt (stencil
  sheets are readable but off by default).
- **USD import** (`.usd`, `.usda`, `.usdc`, `.usdz`) and **Alembic import** (`.abc`, Ogawa).
- **Path-traced Rendering mode** in the 3D view (GPU), plus `--path-trace [samples]`.
- **GPU baking** (ambient occlusion, thickness, curvature) behind a "Use GPU for baking"
  preference, and much faster big projects: parallel save, compositor and bake speedups.
- **Brush upgrades**: stroke smoothing with catch-up, scatter/particle mode, smudge strength,
  smear and material, 22 built-in brush presets.
- **New filters**: Gradient Map, Histogram Scan, Histogram Range, Median, Warp.
- **14 more smart materials and 15 more smart masks**, with shelf categories and descriptions.
- **Community pull requests**: painting in the 2D view with per-channel brush switching, folder
  hierarchy in the Layers panel, radial symmetry (2-64 copies), mesh reload (keep UVs or
  reproject paint), ID Color Mask, Edit in PhotoCraft (PSD round trip), pen pressure.
- **Platform builds**: macOS universal, Linux aarch64 and Windows arm64 packaging, an
  architecture-aware updater and Cmd shortcut hints on macOS (not yet tested on that hardware).

### Fixed
- Viewport render targets are clamped to the device texture limit (crash on very large windows
  with Mesa/RADV).
- Bake Match by Name: rays from a low part only hit its own high part.
- Long lists in New Project wrap; saved window layout is validated; start-up falls back to an
  error window instead of closing.
- Painting a stroke across a hard edge stays gap-free and keeps its width.

## 0.1.8 — 2026-10-22

### New
- **Clone and Smudge tools**, and **Project from the view** for brush images (camera projection).
  Clone: Ctrl+click sets the source, later strokes keep the offset. Smudge drags paint along
  with Flow as strength. Both work on paint layers and masks.
- **New Project window** (File, Welcome screen): pick a model and see triangles, materials,
  objects, UV range, UDIM tiles and warnings before creating anything. Choose template,
  resolution, texture-set split (by material / object / one set), UDIM option, normal format
  and an optional high-poly model. Your last choices are remembered.
- **UDIM**: a model with several UV tiles becomes one texture set per tile, each with its own
  layers; export as `.1001` file names or one folder per tile.
- **Export checkboxes**: every output map is listed per texture set with checkboxes, Select
  all / None / Invert and a live file count. Alt+click a map to export only that one. The
  selection and the project's normal-map format are saved in the project and now really apply
  to exported normal maps.
- **Engine presets** for Unity URP and Godot 4; the Unreal preset is renamed "ORM packed".
- **Height and Bent Normal bakes** (Bake window and 2D view; both also work as generator sources).
- **Viewport rendering**: tone mapping (ACES, Filmic, Reinhard, Linear), exposure, bloom,
  ambient occlusion, and emission glow and glare streaks (Render quality window). File >
  Render image saves a still (1024-4096 px, optional 2x supersampling); Turntable saves
  24-120 numbered PNG frames.
- **Emission** can be switched on from Properties (+ emiss chip), starting white at intensity 3.
- **Shelf content**: 15 new smart materials (20 in total), 16 new smart masks (21 in total) and
  five new procedural generators (Dirt, Cracks, Streaks, Speckles, Pores).
- **50 new normal maps and 50 new brush alphas** in the CC0 starter pack: now 80 + 80, all CC0.
- **10 built-in HDRI environments** (Paint Booth, Ceramic Gallery, Library Hall, Atelier
  Windows, Redwood Creek, Alpine Lake Blue Hour, Salt Flats Twilight, Glasshouse Morning, Neon
  Arcade, Orbital Atrium) next to the five studio/sky presets. They are AI-generated
  panoramas with synthesized HDR lighting, CC0 (see `assets/environments/CREDITS-CC0.txt`).
  The full-size 2048x1024 originals are an optional extra download on the release page.
- Material filtering, effect reordering and stage thumbnails, Bevel / Mask Outline / Blur /
  Sharpen / Highpass / Directional Blur filters and Natural Edge Wear controls (details below).

### Changed
- Viewport tone mapping, bloom, AO and glow are display-only; exported textures are never affected.
- Package size grows: the starter pack is about 60 MB instead of 13 MB and the bundled
  environments add about 16 MB, because all images ship inside the program (see the release notes
  for installer sizes).
- Project files use schema 13; older projects open unchanged. Saving with this version
  needs this version or newer to reopen.

### Fixed
- Natural and Exposed Edge Wear connectivity, curvature at hard corners and UV borders,
  maximum Spread at low Level, high-poly bakes without UVs, live baked-normal layers and bake
  error reporting (details below).
- Brush slots accept drops; wrap and filter audits from the 0.1.8 development cycle.
- UVs outside the 0..1 tile range are no longer silently merged into tile 1001.

### Removed
- The browser version (WebAssembly build and its GitHub Pages site). SubCraft is a desktop
  app for Windows and Linux; nothing changes for desktop users (ADR-0038).

### Limitations
- Turntable export writes PNG frames only: there is no GIF or MP4 encoder.
- UDIM has no 2D tile picker and no "apply to all tiles" command; layer stacks are per tile.
- Clone copies from a point (no heal or seam blending); camera projection projects once per
  stroke, not per stamp.
- Windows installers and packages are not code-signed yet, so SmartScreen may warn.

### Details of earlier work in this release

#### Rendering
- Filter minified material textures with incremental GPU mipmaps, reducing fine PBR grain
  and shimmer at distance. Preserve sparse uploads, original/exported texels and the Nearest
  albedo pixel-art mode. Verified with native 4K wood/metal imports and numeric GPU tests.

#### Distribution
- Prepare signed release checks: pinned tools/actions, locked dependencies, app/installer
  signatures, Defender reports, checksums and GitHub provenance. Publishing requires an
  enrolled signing identity. Add an offline Sandbox smoke-test harness; hosted signing
  and guest execution remain unverified on this development PC.

#### UI
- Drag effect names/rows/preview squares to reorder within their content or mask stack. Amber
  insertion guides, edge scrolling and Escape cancellation; the moved effect stays selected
  and each drop is one undo step. Existing layer/shelf dragging is preserved.
- Effect rows show live stage thumbnails: compare the result through each Paint, Fill, Generator,
  Levels or Filter, click a square to edit, and resize with the existing Layers Preview size
  control. Passthrough folder previews now include the correct lower-stack input.
- Shelf is now on the left by default. Parts, Texture Sets and History share bottom-center
  tabs. Wide Texture Sets panels arrange set selection, resolution/filter and bake/mesh
  controls horizontally; narrow sidebars retain the vertical layout.
- Shelf assets wrap within narrow panels and scroll vertically; compact category dropdowns
  replace clipped tabs. Shelf and Layers have independent, remembered preview-size sliders
  beneath their lists, with adaptive layer rows and single-line asset names.
- Softer neutral charcoal theme, warm gray text, restrained amber accents and thin sliders
  with circular handles. Near-square buttons and interface scaling are retained.
- Layers show larger content/mask previews, type/effect counts and a quiet blend/opacity
  column. Compact nested effects have connecting lines and collapsible domain headers.

#### New
- Non-destructive Bevel and Mask Outline on content, masks and adjustment folders. Radius,
  Threshold, relief Amount and Inner/Outer/Both borders; consistent UV contour distances,
  scaled thumbnails, undo and exact export. Schema 12 preserves older stacks.
- Directional Blur with UV angle/radius and Highpass with detail scale/amount on content,
  masks and adjustment folders. Existing undo, worker previews and exact export are retained;
  schema 11 preserves older projects and smart resources.
- Non-destructive Gaussian Blur and Sharpen effects for layer content, masks and adjustment
  folders. Radius/Amount controls, continuous cross-tile sampling, soft paint coverage without
  dark fringes, scaled thumbnails and exact undo/save/export. Schema 10 opens older projects.
- Non-destructive Contrast, HSL, Threshold and Clamp content filters; Contrast/Threshold/Clamp
  on masks. Select an effect for its own parameters, channel and blending. Filters preserve
  paint coverage, support undo and save in projects/Smart Materials/Masks (schema 9).
- Folder Filter/Levels adjustments: process children in Normal mode or the lower accumulation
  in Passthrough mode, limited by the folder mask and opacity.
- Natural Edge Wear: Spread and Variation controls grow irregular wear from connected convex
  edges, including at Breakup 0. Spread is independent of Level. Existing masks can opt in through
  Natural edge wear; new Edges generators enable it by default. Schema 8 preserves legacy
  generators and saves the new controls in projects/smart recipes.
- Generator Pattern size, Seed/Next and Reduce repetition controls. New Edges/Cavity effects
  start at 0.3 breakup; organic volume noise varies across faces while remaining UV-seam continuous.
- Compact fill/Fill-effect/brush channel toggles, Alt-click solo and hidden disabled rows.
- Red symmetry-plane surface guides with a Show symmetry guides switch in the mirror popup.
- High-poly preview automatically refreshes when its source file changes. Successful bakes
  return to Material. Albedo filtering is now only in Texture Sets; Rotation sits below Tiling.
- Project schema 7 preserves legacy generator breakup when reading earlier projects and recipes.
- Bake inspection: blue high-poly/red exposed low-poly surfaces and adjustable front/rear
  cage wireframe before baking. Geometry retains its exported alignment.
- Live bake maps: completed maps appear on the low-poly model while remaining maps compute;
  follow automatically or inspect a finished map, then return to the material view.
- Albedo filtering: choose Bilinear or Nearest beneath Resolution in the Texture Sets panel.
  Nearest preserves imported pixel art through projection, painting, working-size
  changes, preview and exported maps. The choice is undoable and saved per texture set.
- Older projects open with Bilinear. Current saves require this build or a newer reader
  supporting schema 9.

#### Fixed
- Baked convex corners beside separate parts no longer lose wear when Natural edge wear is
  off. Rebake Curvature to update stored maps; flat contact creases retain their concavity.
- Maximum Spread now reaches its full distance at low Level values such as 0.065. Existing
  Natural masks retain settings but may change width at Level values other than 0.5.
- Natural wear stays connected at the default crate's body/post joins where contact curvature
  previously erased edge coverage. Geometric seam matching tolerates float-rounding splits.
- Curvature no longer weakens at exact hard corners and UV-border vertices due to triangle
  centroid direction, preventing holes in high-threshold Edge Wear. Rebake Curvature in existing
  projects to update stored maps.
- High-poly bake sources can import without UVs; UVs are required only on the painting model.
- High-poly normal bakes appear through an editable live Baked normal layer and export with
  the material. Existing mesh-map references are reused on rebake.
- Bake errors/completion stay visible in the dialog. Misaligned/out-of-cage sources report
  failure, partial ID projection misses no longer crash, and partial job failures are reported.

## 0.1.7 — 2026-10-18

### Faster
- Desktop viewport compositing now runs in the background. Cold procedural tiles no longer
  block the UI thread; the newest edit wins and export waits for the exact complete result.
  Large texture changes appear progressively while the controls remain available.
- Generator, material, opacity, blend and Levels edits reuse cached work instead of rebuilding
  every procedural field. The 4K demo measures roughly 14–15 ms median editing frames on the
  development PC; initial graphics setup can still cause a startup pause.
- Procedural patterns are computed once and reused; only the pattern you are editing is
  recomputed. Generating them is also about twice as fast, with exactly the same look.
- Only the parts of a texture that actually changed are sent to the graphics card.
- New GPU textures clear to their fill value and upload only allocated tiles, reducing the
  cost of opening a sparse 4K stack.

### New
- Paint texture images into individual brush channels, including normal maps, or paint a whole
  imported material. UV, planar and triplanar projection share scale/rotation/offset controls;
  normals support Replace and renormalized detail blending. Brush presets embed the images.
- Layer rows show real thumbnails of each layer's content (for the channel picked above the
  Layers list) and, beside it, its mask. Click the content or the mask thumbnail to choose what
  you edit and paint; the selected one has an orange outline.
- Mask Properties: enable/disable, invert (as an editable effect, nothing is lost), copy/paste
  a mask between layers, remove, a grayscale UV preview, and the mask's effects with move,
  duplicate, blend and opacity controls. Shift+click a mask thumbnail to disable it, Alt+click
  to preview it. Adding a white or black mask selects it right away.
- Effects on layer content: each paint or fill layer now has its own effect stack (Paint,
  Fill, Levels), separate from its mask's stack. The selected layer lists the effects of the
  content or mask (whichever thumbnail you clicked) under its row: click one to edit it in
  Properties, use the eye to hide it, right-click to reorder, duplicate or delete.
- Paint effects: select one and the brush paints into it, so you can paint on top of fill
  layers and erase that paint later without touching the fill. Mask Paint effects too.
- Projects now use format 5. Older projects open unchanged; projects with content effects
  need this version to open.
- A compact brush toolbar above the 3D View, grid/axis controls, a symmetry and lazy-mouse
  popover, adjustable UI size, calmer controls, and alternating rows in Layers, Parts and History.

### Fixed
- Properties follows layer/content/mask/effect selection instead of staying on the brush.
- Starting background compositing preserves existing synchronous results. Exporting or
  sampling during a refresh no longer leaves the viewport with stale tiles.

### Still in development
- General filters such as Blur, Sharpen and Bevel, Compare Mask, and Anchor Points are not
  included yet. Available mask effects are Paint, Fill, image, Generator, Levels and Invert;
  paint/fill layer content supports Paint, Fill and Levels.

## 0.1.6

### Fixed
- Importing a texture set with an ambient occlusion map adds an Ambient Occlusion channel to
  the texture set instead of skipping the map, so the texture's AO reaches the viewport and the
  Unreal / Unity / glTF exports. Texture sets without their own AO still use baked AO.
- Shelf → Textures → Import textures… now also turns the picked maps into one fill-layer
  material (base color, roughness, AO…) on the selected texture set, besides keeping them on
  the shelf. Images whose names don't say which map they are only go to the shelf.
- Saved smart materials that use images showed a blank white thumbnail; the preview now has
  their images. Smart material and smart mask thumbnails are shown on a sphere.
- The brush keeps painting where it overlaps the model when its center moves just past the
  model's edge, instead of stopping.
- Removed the orange object/part hover overlay entirely, including part-picking mode and
  hovering the Parts list. Right-click actions, part-mask picking and I/H/Esc shortcuts remain
  available without changing the model's displayed colors.

### New
- 3D View toolbar: render resolution (100 / 75 / 50 / 25 % for speed), anti-aliasing on/off,
  orthographic camera, and a View mode that shows the full material or one channel (base
  color, normal, roughness, metallic, height, AO) on the model. Remembered between launches.
- Texture Sets → Resolution: change a texture set's working resolution (128 to 4096) at any
  time, or apply it to every texture set. Painted strokes and masks are resampled; one undo
  step brings the old ones back. Lower is faster to paint and fill.
- Update notice: when SubCraft starts it checks GitHub for a newer release in the background;
  if there is one, a small window points at the green Update button (Update now / Later).
  Turn it off in Edit → Preferences → "Check for updates when SubCraft starts".
- Blend mode and opacity are now on the right of every layer row (for the channel picked at
  the top of the Layers panel) instead of in a separate block under the list.
- Clear ArtCraft independence notice in the README, on the welcome screen and in the new
  Help → About SubCraft window: SubCraft is not officially developed by, affiliated with,
  or endorsed by ArtCraft.
- Desktop graphics selection in Edit → Preferences: Automatic, DirectX 12 on Windows and
  OpenGL on Windows/Linux, with the active API shown. The setting persists immediately and
  applies at next launch; save your project before restarting. Failed explicit API startup
  retries Automatic and opens Preferences with an explanation. `WGPU_BACKEND` still overrides
  the preference. Browser settings report the browser's active API.

## 0.1.5

Published desktop packages: Windows installer 23.22 MB, Windows ZIP 24.87 MB and Linux x64
archive 26.39 MB. The browser module is 16.74 MB; full starter PNGs load on demand.

### New
- **CC0 texture starter pack**: 30 tileable 1024px normal maps and 30 brush alphas supplied by
  Aalzard, with a Starter pack shelf category, thumbnails and a Tileable filter. Normal maps drag
  onto Normal or create a normal-only fill layer. Full images are bundled offline on desktop and
  fetched on demand in the browser; lossless optimization reduced 13,894,995 bytes to 12,928,272.
  Shelf thumbnails total 340,359 bytes. Credits ship with desktop and web packages.
- **Texture/alpha preview**: 1×1, 2×2 and 3×3 tile views, lit normal sphere and sample alpha stroke;
  normal strength, flip-green (OpenGL/DirectX), bump inversion, alpha brightness/contrast, scale,
  rotation, repeat/mirror/clamp and seamless edge blend. Changes apply to a copy and adjusted
  normal maps embed in saved projects. Pixel work is split across frames; Save/Export and update
  restart wait for pending application.
- **Editable pen/Bézier paths**: select Pen (P), click points in the 3D or 2D view and drag to
  create curves. Move anchors and handles, break mirrored handles with Shift, close/open paths,
  choose Corner/Smooth points, delete points, and adjust width, hardness, opacity and PBR channel
  values. Paths live on their own editable layers, support undo/redo, and remain editable after
  save/load or duplication. Raster work is split across frames; saving/exporting and update
  restart wait for pending path edits. Project schema 4 stores path parameters and their tiled
  raster cache; schemas 1–3 still load. Width follows UVs; use separate paths across UV seams and
  the 2D view for handles outside UV islands.
- **Layer tree editing**: drag rows or names above/below layers, into folders, and out to either
  end of the top level, with visible drop guides and scrolling at the list edges. Folder arrows
  expand/collapse; dropping inside opens the folder. Double-click/F2 renames inline, Enter accepts,
  Esc cancels. Right-click also offers grouping, moving into folders and moving to the top level.
  Moves preserve UUIDs, masks and children, are undoable, and survive save/load. Adapted from
  CalangoTech's Studio fork, with destination validation moved into the app controller.
- **Welcome screen and quick start**: New from a model, Open project, desktop recent files,
  Try the sample, What's new and a six-step in-app guide. Help reopens them; turn off the
  startup screen in Edit → Preferences. An illustrated `docs/getting-started.md` is linked
  from the README. Missing recent files are marked and removable. Update restarts open the
  restored workspace directly.

### Fixed
- **Browser export downloads every map in one ZIP** instead of triggering separate downloads
  that browsers could silently drop after the first PNG. The archive uses the desktop renderer,
  encoding, padding and templates; project Save remains a separate `.subcraft` download.
- Long project names no longer overlap top-bar menus or actions in a narrow window.
- The welcome hub fits narrow windows and wraps its actions to keep them visible.

## 0.1.4

### New
- **In-app desktop updates**: a green **Check / update** button in the top bar checks the latest
  stable GitHub release, downloads the matching installer or portable package, verifies its
  SHA-256 digest, installs it and restarts. A private project checkpoint restores unsaved work
  and the original save path. Failed installation returns to the previous app and workspace.
  Windows installations keep their per-user/all-users mode; all-users updates ask for Windows
  permission. Windows and Linux x64 portable updates replace only the executable.

## 0.1.3

### New
- **Right-click texturing and Parts**: fill or paint only the clicked piece/UV island, mask a
  layer, add edge-wear/dirt/directional/position generator masks, pick color/material and
  isolate/hide pieces (I/H; Esc restores). Parts lists connected pieces, UV islands, material
  IDs and imported OBJ/FBX/glTF object names. Named objects and mask domains use project schema
  3; older projects still open. The layer menu now includes paint/fill layers, masks and effects.
- **Eyedropper**: unlit linear color/material sampling, adapted from CalangoTech's Studio fork.
  Part masks now prevent paint writes outside their selection, even if the mask is later removed.
- **Report a bug** (Help menu): opens a new GitHub issue in your browser with your SubCraft
  version, OS and GPU already filled in, and tells you which log file to attach. Nothing is sent
  automatically.
- **Log files and crash reports**: SubCraft writes a log (`%LOCALAPPDATA%\SubCraft\logs`, last 5
  runs, Help → Show log files) with the version, OS, GPU, recent actions and errors. If it
  crashes, a crash report is saved in `%LOCALAPPDATA%\SubCraft\crashes` and shown on the next
  start, with a button to report it.
- New GitHub issue forms for bug reports and feature requests.
- **Autosave and crash recovery**: SubCraft saves a recovery copy of the open project in the
  background every 5 minutes (change it in Edit → Preferences) and after big operations like
  baking or applying a smart material. Copies go to `%LOCALAPPDATA%\SubCraft\recovery` (the last 3
  are kept), never over your own `.subcraft` file. If SubCraft crashes or gets killed, the next
  start asks *"SubCraft didn't close properly. Recover your last session?"* with Recover / Discard /
  Show folder. In the browser it reminds you to download a backup instead, and closing the tab
  with unsaved work asks first.
- **Web version**: use SubCraft in the browser at https://aalzard.github.io/subcraft/ (needs
  WebGPU). Open uploads files, Save and Export download them. FBX is desktop only, and big
  operations are slower than in the desktop app.

### Changed
- Windows packaging respects `CARGO_TARGET_DIR`, so custom build folders cannot accidentally
  package an older executable from `target/`. Packaging-path regressions run in CI, and version
  bump pull requests also build both desktop packages.
- Shelf thumbnails no longer pause the app while they render.

## 0.1.2

### New
- **Parts**: show a layer only on some pieces of the model, like an axe's blade. Properties →
  Parts → *Pick parts in the 3D view*, then click pieces to show or hide the layer there (the piece
  under the cursor lights up). Painting, fills, smart materials and export all respect it, and it
  is saved in the project. Parts are the separate (unconnected) pieces of the mesh.

### Changed
- **New app icon**: an engraved hand on orange, used for the program, the window and taskbar, the
  installer and the Linux menu entry.

## 0.1.1

### New
- **Textures in the shelf**: Shelf → Textures lists every image you imported (or put in
  `Library\textures`), sorted into Base Color / Normal / Roughness… by file name. Drag one onto a
  channel row in Properties to use it there, or onto the model / a layer for a new fill layer.
- **Tiling X / Y and offset**: fill projections tile and shift on each axis separately (Link keeps
  them equal), with a reset button.
- **Channel strength sliders**: every fill channel has a power slider — Normal and Height
  strength, Roughness / Metallic / AO strength, Base Color brightness, Emissive intensity. Saved in
  projects (older projects open at full strength).

### Fixed
- SubCraft crashed at startup on some PCs (older Intel graphics drivers, `igvk64.dll`). On
  Windows it now runs on Direct3D 12 instead of Vulkan; set `WGPU_BACKEND=vulkan` to go back.

## 0.1.0

### New
- **Linux build**: `SubCraft-<version>-linux-x86_64.tar.gz` with an `install.sh` that adds SubCraft
  to your application menu (no root needed).
- **Windows installer**: `SubCraft-<version>-setup.exe` with Start Menu shortcut, optional desktop
  shortcut, uninstaller in Settings → Apps and `.subcraft` file association. A portable zip is
  still available. (#10)
- **Use your own images**: any PNG / JPG / TGA / TIF / EXR in a fill layer channel, with UV,
  tri-planar or planar projection, tiling and rotation. Images are saved inside the project. (#11, #13)
- **Import texture set**: select a texture's maps (base color, roughness, normal, height, metallic,
  AO…) and get one fill layer. Files are matched by name; glossiness and DirectX normal maps are
  converted automatically. Find it in the Layers toolbar, the Layer menu and Shelf → Materials. (#12, #13)
- **Image masks**: use a black & white image or a logo with transparency as a mask effect. (#13)
- **Your library** in `Documents\SubCraft\Library`: imported brush tips and HDRIs stay in the shelf
  after a restart. Right-click library items to show or remove them. (#14)
- **Save smart materials and smart masks**: right-click a layer → *Save as smart material* or
  *Save mask as smart mask*, then reuse them in any project from the shelf. (#15)
- **Shelf search and filters**: search box plus *All*, *Mine* and category chips. (#16)
- **Brush presets**: save size, flow, tip, jitter, symmetry and material from the Brush panel;
  presets appear first in Shelf → Brushes. (#17)
- **Drag and drop**: drag materials, smart materials and smart masks onto the model (applies to
  the part under the cursor) or onto a layer. (#18)
- **Stencils**: paint through an image laid over the 3D view. Hold S and drag to move, rotate or
  scale it; hold N to paint without it. (#20)

### Fixed
- Projects containing TGA images could not be reopened. (#11)
- Edge wear and other generator masks followed UV seams instead of the model's edges. (#6)
- Layer rows overlapped the Blend / Opacity controls in a short Layers panel. (#19)

### Changed
- Project file schema 2 (image masks). Older projects open unchanged; older SubCraft versions
  can't open projects saved with this version. (#13)
