//! End-to-end tests: tool calls through `Server::call`, the same entry point the stdio loop uses,
//! on SubCraft's built-in sample crate. Rendering is optional (CI machines may have no adapter);
//! everything else runs on the CPU.

use serde_json::{Value, json};

use crate::server::Server;

/// A fresh folder under the system temp dir, removed when dropped.
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("subcraft-mcp-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn join(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Call a tool and return (is_error, the first text item parsed as JSON, or as a string).
fn call(server: &mut Server, name: &str, args: Value) -> (bool, Value) {
    let reply = server.call(name, args);
    let is_error = reply["isError"].as_bool().expect("isError is always set");
    let text = reply["content"]
        .as_array()
        .and_then(|c| c.iter().find(|i| i["type"] == "text"))
        .and_then(|i| i["text"].as_str())
        .unwrap_or_default()
        .to_string();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (is_error, body)
}

#[track_caller]
fn ok(server: &mut Server, name: &str, args: Value) -> Value {
    let (err, body) = call(server, name, args);
    assert!(!err, "{name} failed: {body}");
    body
}

#[track_caller]
fn fails(server: &mut Server, name: &str, args: Value) -> String {
    let (err, body) = call(server, name, args);
    assert!(err, "{name} should have failed, got {body}");
    body.as_str().map(str::to_string).unwrap_or_else(|| body.to_string())
}

fn sample(server: &mut Server) {
    ok(server, "project_new", json!({ "model_path": "sample", "resolution": 256 }));
}

fn layer_names(server: &mut Server, texture_set: &str) -> Vec<String> {
    fn walk(nodes: &Value, out: &mut Vec<String>) {
        for l in nodes.as_array().into_iter().flatten() {
            out.extend(l["name"].as_str().map(str::to_string));
            walk(&l["children"], out);
        }
    }
    let list = ok(server, "layers_list", json!({ "texture_set": texture_set }));
    assert_eq!(list["texture_set"], json!(texture_set), "{list}");
    let mut names = Vec::new();
    walk(&list["layers"], &mut names);
    names
}

#[test]
fn every_defined_tool_is_dispatched_and_closed_to_unknown_arguments() {
    let defs = crate::tools::definitions();
    assert!(defs.len() >= 49);
    let mut server = Server::new();
    for d in &defs {
        let name = d["name"].as_str().unwrap();
        assert_eq!(d["inputSchema"]["additionalProperties"], json!(false), "{name}");
        // With no project open every tool either works or explains itself; none is unknown.
        let (_, body) = call(&mut server, name, json!({}));
        assert!(!body.to_string().contains("unknown tool"), "{name} is listed but not dispatched");
    }
    assert!(fails(&mut server, "no_such_tool", json!({})).contains("unknown tool"));
}

/// QA 2026-11: a line that was not UTF-8 ended the server, and a message that was not an object
/// or an empty batch got no reply, so the client waited forever.
#[test]
fn every_malformed_line_gets_an_error_reply() {
    let mut server = Server::new();
    let code = |reply: Option<Value>| reply.expect("a reply")["error"]["code"].as_i64();
    assert_eq!(code(crate::reply_to_line(&mut server, b"{\"id\":1,\"method\":\"ping\"\xff}\n")), Some(-32700));
    assert_eq!(code(crate::reply_to_line(&mut server, b"[]\n")), Some(-32600));
    assert_eq!(code(crate::reply_to_line(&mut server, b"5\n")), Some(-32600));
    let batch = crate::reply_to_line(&mut server, b"[\"x\", {\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}]").expect("a reply");
    assert_eq!(batch[0]["error"]["code"], json!(-32600), "{batch}");
    assert_eq!(batch[1]["id"], json!(2), "{batch}");
    assert!(crate::reply_to_line(&mut server, b"  \r\n").is_none(), "blank lines need no reply");
    assert!(crate::reply_to_line(&mut server, b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}").is_none());
    // The server still answers after all of that.
    let pong = crate::reply_to_line(&mut server, b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}").expect("a reply");
    assert_eq!(pong["result"], json!({}), "{pong}");
}

/// QA 2026-11: a call to a tool that does not exist came back as a tool result with isError,
/// which MCP reserves for a tool that ran and failed; the spec asks for error -32602.
#[test]
fn an_unknown_tool_is_a_protocol_error() {
    let mut server = Server::new();
    let reply = crate::reply_to_line(&mut server, br#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#).expect("a reply");
    assert_eq!(reply["error"]["code"], json!(-32602), "{reply}");
    assert_eq!(reply["id"], json!(7), "{reply}");
    let reply = crate::reply_to_line(&mut server, br#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"project_info","arguments":{}}}"#).expect("a reply");
    assert!(reply.get("result").is_some(), "known tools still answer with a result: {reply}");
}

#[test]
fn unknown_arguments_are_reported_with_the_valid_names() {
    let mut server = Server::new();
    sample(&mut server);
    // `size` is not a render_preview argument (width/height are): it used to be ignored silently.
    let msg = fails(&mut server, "render_preview", json!({ "size": [384, 384] }));
    assert!(msg.contains("`size`") && msg.contains("width") && msg.contains("height"), "{msg}");
    let msg = fails(&mut server, "layer_add", json!({ "type": "fill", "colour": "#ff0000" }));
    assert!(msg.contains("`colour`") && msg.contains("fill"), "{msg}");
    // Nothing was added by the rejected call.
    assert!(!layer_names(&mut server, "Body").iter().any(|n| n.contains("Fill")));
}

/// QA 2026-11: mask_add_effect / content_add_effect with a bad `blend` failed only after adding
/// the effect (and a black mask), so the error left them in the project.
#[test]
fn a_bad_effect_blend_adds_nothing() {
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body" }));
    let steps = ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len();
    let e = fails(&mut server, "mask_add_effect", json!({ "layer": "F", "texture_set": "Body", "effect": { "type": "levels" }, "blend": "no-such-blend" }));
    assert!(e.contains("blend mode"), "{e}");
    let e = fails(&mut server, "content_add_effect", json!({ "layer": "F", "texture_set": "Body", "effect": { "type": "levels" }, "blend": "no-such-blend" }));
    assert!(e.contains("blend mode"), "{e}");
    assert_eq!(ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len(), steps, "nothing was added");
}

#[test]
fn annotations_mark_writing_tools_destructive() {
    let defs = crate::tools::definitions();
    let ann = |n: &str| defs.iter().find(|d| d["name"] == n).unwrap()["annotations"].clone();
    // render_preview and render_texture write a PNG when given save_path (QA 2026-11: they were
    // marked read-only).
    for n in ["project_save", "export_textures", "export_scene", "layer_delete", "save_to_library", "open_in_app", "render_preview", "render_texture"] {
        assert_eq!(ann(n)["destructiveHint"], json!(true), "{n}");
        assert_eq!(ann(n)["readOnlyHint"], json!(false), "{n}");
    }
    for n in ["layers_list", "project_info", "status", "pick"] {
        assert_eq!(ann(n)["readOnlyHint"], json!(true), "{n}");
        assert_eq!(ann(n)["destructiveHint"], json!(false), "{n}");
    }
    assert_eq!(ann("open_in_app")["openWorldHint"], json!(true));
    assert_eq!(ann("layer_add")["openWorldHint"], json!(false));
}

#[test]
fn image_saves_must_be_png_files() {
    let dir = TempDir::new("png");
    let victim = dir.join("notes.txt");
    std::fs::write(&victim, "keep me").unwrap();
    let mut server = Server::new();
    sample(&mut server);
    let msg = fails(&mut server, "render_texture", json!({ "channel": "base_color", "save_path": victim }));
    assert!(msg.contains(".png"), "{msg}");
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
    let msg = fails(&mut server, "render_preview", json!({ "save_path": dir.join("view.jpg") }));
    assert!(msg.contains(".png"), "{msg}");

    let png = dir.join("sub/base.png");
    let body = ok(&mut server, "render_texture", json!({ "channel": "base_color", "save_path": png }));
    assert!(body["saved"].as_str().is_some_and(|s| s.ends_with("base.png")), "{body}");
    let img = image::open(&png).unwrap();
    assert!(img.width() > 0 && img.height() > 0);
    assert!(crate::tools::png_path(std::path::Path::new("a/b.PNG")).is_ok());
    assert!(crate::tools::png_path(std::path::Path::new("a/.png")).is_err());
}

/// QA 2026-11: text styles were lost or ignored: `bold` alone replaced a system font with DejaVu
/// Sans Bold, `bold: false` could not un-bold, `italic` alone did nothing, and a style a bundled
/// family lacks was dropped silently.
#[test]
fn text_bold_and_italic_keep_the_family_and_say_when_they_cannot() {
    let mut server = Server::new();
    sample(&mut server);
    let t = ok(&mut server, "text_add", json!({ "text": "Hi", "texture_set": "Body", "name": "T", "bold": true }));
    assert_eq!(t["font"], json!({ "bundled": "DejaVu Sans Bold" }), "{t}");
    let t = ok(&mut server, "text_update", json!({ "layer": "T", "texture_set": "Body", "bold": false }));
    assert_eq!(t["font"], json!({ "bundled": "DejaVu Sans" }), "bold: false un-bolds: {t}");
    let e = fails(&mut server, "text_update", json!({ "layer": "T", "texture_set": "Body", "italic": true }));
    assert!(e.contains("italic"), "{e}");
    let e = fails(&mut server, "text_update", json!({ "layer": "T", "texture_set": "Body", "font": "DejaVu Serif", "bold": true }));
    assert!(e.contains("no bold"), "{e}");
    let t = ok(&mut server, "text_update", json!({ "layer": "T", "texture_set": "Body", "font": "Some Family", "italic": true }));
    assert_eq!(t["font"], json!({ "system": "Some Family", "bold": false, "italic": true }), "{t}");
    let t = ok(&mut server, "text_update", json!({ "layer": "T", "texture_set": "Body", "bold": true }));
    assert_eq!(t["font"], json!({ "system": "Some Family", "bold": true, "italic": true }), "the family and italic stay: {t}");
}

/// QA 2026-11: layer_add / fill_set added the channels a fill spec named to the texture set
/// before reading the spec, so a bad spec failed with those channels (and their undo steps) left
/// behind.
#[test]
fn a_bad_fill_spec_adds_no_channels() {
    let mut server = Server::new();
    sample(&mut server);
    let has_emissive = |server: &mut Server| ok(server, "project_info", json!({})).to_string().contains("emissive");
    assert!(!has_emissive(&mut server), "the sample starts without Emissive");
    let steps = |server: &mut Server| ok(server, "history", json!({}))["entries"].as_array().unwrap().len();
    let before = steps(&mut server);
    fails(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body", "fill": { "emissive": { "image": "no-such-image.png" } } }));
    fails(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body", "fill": { "emissive": [1.0, 0.0, 0.0] }, "projection": { "mode": "no-such-mode" } }));
    assert!(!has_emissive(&mut server) && steps(&mut server) == before, "layer_add left nothing behind");
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body" }));
    let before = steps(&mut server);
    fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "channels": { "emissive": { "image": "no-such-image.png" } } }));
    fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "channels": { "emissive": { "low": 0.2 } } }));
    assert!(!has_emissive(&mut server) && steps(&mut server) == before, "fill_set left nothing behind");
    ok(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "channels": { "emissive": [1.0, 0.0, 0.0] } }));
    assert!(has_emissive(&mut server), "a good spec still adds the channel");
}

#[test]
fn fill_layer_reaches_the_exported_base_color() {
    let dir = TempDir::new("export");
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "Red", "texture_set": "Body", "fill": { "base_color": "#ff0000", "roughness": 0.25 } }));
    let body = ok(&mut server, "export_textures", json!({ "dir": dir.join("out") }));
    let files: Vec<String> = body["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    let base = files
        .iter()
        .find(|f| {
            let n = std::path::Path::new(f).file_name().unwrap().to_string_lossy().to_lowercase();
            n.contains("body") && (n.contains("basecolor") || n.contains("base_color") || n.contains("albedo"))
        })
        .unwrap_or_else(|| panic!("no Body base color map in {files:?}"));
    let img = image::open(base).unwrap().to_rgba8();
    // Infinite padding fills every texel, so any pixel shows the fill.
    for (x, y) in [(img.width() / 2, img.height() / 2), (0, 0), (img.width() - 1, img.height() - 1)] {
        let p = img.get_pixel(x, y).0;
        assert!(p[0] >= 250 && p[1] <= 5 && p[2] <= 5, "pixel ({x},{y}) is {p:?}, expected sRGB red");
    }
}

/// QA 2026-11: texture_set_update renamed the set (and made any earlier change) before finding
/// that a later argument was bad, so the error left half the update applied.
#[test]
fn a_bad_texture_set_update_changes_nothing() {
    let mut server = Server::new();
    sample(&mut server);
    let steps = |server: &mut Server| ok(server, "history", json!({}))["entries"].as_array().unwrap().len();
    let before = steps(&mut server);
    fails(&mut server, "texture_set_update", json!({ "texture_set": "Body", "name": "Renamed", "resolution": 300 }));
    fails(&mut server, "texture_set_update", json!({ "texture_set": "Body", "name": "Renamed", "add_channels": ["emissive", "no-such-channel"] }));
    fails(&mut server, "texture_set_update", json!({ "texture_set": "Body", "name": "Renamed", "remove_channels": ["emissive"] }));
    assert_eq!(steps(&mut server), before, "nothing was changed");
    assert!(!ok(&mut server, "project_info", json!({})).to_string().contains("Renamed"));
    ok(&mut server, "texture_set_update", json!({ "texture_set": "Body", "name": "Renamed", "add_channels": ["emissive"] }));
    assert!(ok(&mut server, "project_info", json!({})).to_string().contains("Renamed"));
}

#[test]
fn layers_masks_painting_undo_and_save_round_trip() {
    let dir = TempDir::new("session");
    let mut server = Server::new();
    // Errors before a project exists.
    assert!(fails(&mut server, "layer_add", json!({ "type": "fill" })).contains("no project"));
    sample(&mut server);

    ok(&mut server, "bake_mesh_maps", json!({ "maps": ["curvature", "ambient_occlusion"], "size": 128 }));
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "Wear", "texture_set": "Trim", "fill": { "base_color": "#d0d0d0" }, "mask": "black" }));
    let fx = ok(&mut server, "mask_add_effect", json!({ "layer": "Wear", "texture_set": "Trim", "effect": { "type": "generator", "kind": "edges", "level": 0.6 } }));
    assert!(fx["effect_id"].as_str().is_some(), "{fx}");
    // Unknown filter/generator fields are errors, not silent resets.
    fails(&mut server, "mask_add_effect", json!({ "layer": "Wear", "texture_set": "Trim", "effect": { "type": "generator", "kind": "edges", "levl": 0.6 } }));

    // Paint where the model really is: ask `pick` for the UV under the middle of the default view.
    let picked = ok(&mut server, "pick", json!({ "width": 512, "height": 512, "points": [[256, 256]] }));
    let hit = &picked["points"][0];
    assert_eq!(hit["hit"], json!(true), "{picked}");
    let ts = hit["texture_set"].as_str().unwrap().to_string();
    let uv = [hit["uv"][0].as_f64().unwrap(), hit["uv"][1].as_f64().unwrap()];
    ok(&mut server, "layer_add", json!({ "type": "paint", "name": "Stripe", "texture_set": ts }));
    let stroke = ok(&mut server, "paint_stroke", json!({
        "layer": "Stripe", "texture_set": ts, "points": [[uv[0] - 0.01, uv[1]], [uv[0] + 0.01, uv[1]]],
        "brush": { "size": 5, "channels": { "base_color": "#00ff00" } },
    }));
    assert_eq!(stroke["changed"], json!(true), "{stroke}");
    // A stroke outside every UV island paints nothing and says so.
    let missed = ok(&mut server, "paint_stroke", json!({ "layer": "Stripe", "texture_set": ts, "points": [[-0.5, -0.5]] }));
    assert_eq!(missed["changed"], json!(false), "{missed}");

    // Undo/redo: one step per call.
    let before = ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len();
    ok(&mut server, "layer_add", json!({ "type": "folder", "name": "Group" }));
    assert!(layer_names(&mut server, "Body").contains(&"Group".to_string()) || layer_names(&mut server, "Trim").contains(&"Group".to_string()));
    let undone = ok(&mut server, "undo", json!({}));
    assert_eq!(undone["undone"].as_array().unwrap().len(), 1, "{undone}");
    assert!(!layer_names(&mut server, "Body").contains(&"Group".to_string()) && !layer_names(&mut server, "Trim").contains(&"Group".to_string()));
    ok(&mut server, "redo", json!({}));
    assert_eq!(ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len(), before + 1);

    // Save, reopen, and find the same layers.
    let file = dir.join("crate.subcraft");
    let saved = ok(&mut server, "project_save", json!({ "path": file }));
    assert!(saved["saved"].as_str().unwrap().ends_with("crate.subcraft"));
    // A path without the extension gets it, so a save never writes some other kind of file.
    let other = ok(&mut server, "project_save", json!({ "path": dir.join("other.txt") }));
    assert!(other["saved"].as_str().unwrap().ends_with("other.subcraft"), "{other}");
    ok(&mut server, "project_open", json!({ "path": file }));
    assert!(layer_names(&mut server, "Trim").contains(&"Wear".to_string()));

    // Replacing a modified project needs discard_unsaved.
    ok(&mut server, "layer_add", json!({ "type": "paint", "name": "Unsaved" }));
    assert!(fails(&mut server, "project_new", json!({ "model_path": "sample" })).contains("unsaved"));
    ok(&mut server, "project_new", json!({ "model_path": "sample", "discard_unsaved": true }));

    // Readable errors for bad names.
    assert!(fails(&mut server, "fill_set", json!({ "layer": "nope", "channels": {} })).contains("nope"));
    assert!(fails(&mut server, "layer_add", json!({ "type": "bogus" })).contains("bogus"));
}

/// QA 2026-11: unknown keys were caught only at the top level of a nested setting: a typo inside
/// `backface` was ignored silently. And a real field holding its default value
/// (`cylinder_angle: 360`) was refused as unknown, because it is not written back.
#[test]
fn nested_unknown_keys_are_refused_and_default_valued_fields_accepted() {
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body" }));
    let e = fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "backface": { "angle_deg": 80.0, "hardness": 1.0, "softnes": 0.5 } } }));
    assert!(e.contains("backface.softnes") && e.contains("hardness"), "{e}");
    let e = fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "rotaton_deg": 10.0 } }));
    assert!(e.contains("rotaton_deg") && e.contains("rotation_deg"), "{e}");
    ok(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "cylinder_angle": 360.0, "backface": { "angle_deg": 80.0, "hardness": 1.0 } } }));
}

#[test]
fn render_preview_returns_an_image_when_a_gpu_is_available() {
    let mut server = Server::new();
    sample(&mut server);
    let reply = server.call("render_preview", json!({ "width": 128, "height": 96 }));
    if reply["isError"] == json!(true) {
        let msg = reply["content"][0]["text"].as_str().unwrap_or_default();
        assert!(msg.contains("adapter") || msg.contains("graphics"), "render failed for another reason: {msg}");
        eprintln!("no graphics adapter here; render_preview skipped");
        return;
    }
    let image = reply["content"].as_array().unwrap().iter().find(|c| c["type"] == "image").expect("an image item");
    // Base64 of the PNG signature.
    assert!(image["data"].as_str().unwrap().starts_with("iVBORw0KGgo"));
    assert_eq!(image["mimeType"], json!("image/png"));
}

/// QA 2026-11: save_to_library renamed the layer (an undo step) before finding that `kind` was
/// unknown, so the refused call left the layer renamed.
#[test]
fn save_to_library_with_an_unknown_kind_renames_nothing() {
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body" }));
    let e = fails(&mut server, "save_to_library", json!({ "layer": "F", "texture_set": "Body", "name": "Renamed", "kind": "brush" }));
    assert!(e.contains("kind"), "{e}");
    let names = layer_names(&mut server, "Body");
    assert!(names.contains(&"F".to_string()) && !names.contains(&"Renamed".to_string()), "{names:?}");
}

#[test]
fn flatten_instantiate_and_channel_removal() {
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "Shared", "texture_set": "Body", "fill": { "base_color": "#3366cc" } }));

    let inst = ok(&mut server, "layer_instantiate", json!({ "layers": ["Shared"], "texture_set": "Body" }));
    let sets = inst["instantiated"].as_array().unwrap();
    assert_eq!(sets.len(), 1, "{inst}");
    assert_eq!(sets[0]["texture_set"], json!("Trim"));
    assert_eq!(sets[0]["instances"].as_array().unwrap().len(), 1, "{inst}");
    assert!(fails(&mut server, "layer_instantiate", json!({ "layers": ["Shared"], "texture_set": "Body", "to_texture_sets": ["Body"] })).contains("no other"));

    let before = layer_names(&mut server, "Body").len();
    let flat = ok(&mut server, "layer_flatten", json!({ "layers": ["Shared"], "texture_set": "Body" }));
    assert_eq!(flat["flattened"].as_array().unwrap().len(), 1, "{flat}");
    assert_eq!(layer_names(&mut server, "Body").len(), before + 1);
    ok(&mut server, "undo", json!({}));
    assert_eq!(layer_names(&mut server, "Body").len(), before);

    let has = |server: &mut Server, kind: &str| {
        let info = ok(server, "project_info", json!({}));
        info.to_string().contains(kind)
    };
    ok(&mut server, "texture_set_update", json!({ "texture_set": "Body", "add_channels": ["emissive"] }));
    assert!(has(&mut server, "emissive"));
    ok(&mut server, "texture_set_update", json!({ "texture_set": "Body", "remove_channels": ["emissive"] }));
    let msg = fails(&mut server, "texture_set_update", json!({ "texture_set": "Body", "remove_channels": ["emissive"] }));
    assert!(msg.to_lowercase().contains("emissive"), "{msg}");
}

/// QA 2026-11: one tool call could leave several undo steps (texture_set_update renaming and
/// adding a channel; a fill that needs a new channel), so `undo` undid only part of it.
#[test]
fn one_tool_call_is_one_undo_step() {
    let mut server = Server::new();
    sample(&mut server);
    let steps = |server: &mut Server| ok(server, "history", json!({}))["entries"].as_array().unwrap().len();
    let before = steps(&mut server);
    ok(&mut server, "texture_set_update", json!({ "texture_set": "Body", "name": "Hull", "add_channels": ["emissive"], "hidden": false }));
    assert_eq!(steps(&mut server), before + 1, "{}", ok(&mut server, "history", json!({})));
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "Glow", "texture_set": "Hull", "fill": { "opacity": 0.5 } }));
    assert_eq!(steps(&mut server), before + 2);
    let undone = ok(&mut server, "undo", json!({}));
    assert_eq!(undone["undone"].as_array().unwrap().len(), 1, "{undone}");
    assert!(!layer_names(&mut server, "Hull").contains(&"Glow".to_string()));
    ok(&mut server, "undo", json!({}));
    let info = ok(&mut server, "project_info", json!({})).to_string();
    assert!(info.contains("Body") && !info.contains("Hull") && !info.contains("emissive"), "the whole update is undone: {info}");
}

/// QA 2026-11: brush_set applied size, options and colours before reading `mode` and `tip`, so a
/// bad mode or tip failed with half the brush changed.
#[test]
fn a_bad_brush_set_changes_nothing() {
    let mut server = Server::new();
    sample(&mut server);
    let before = ok(&mut server, "brush_set", json!({}))["brush"].clone();
    fails(&mut server, "brush_set", json!({ "size": 0.37, "channels": { "base_color": [1.0, 0.0, 0.0] }, "mode": "no-such-mode" }));
    fails(&mut server, "brush_set", json!({ "size": 0.37, "symmetry": "x", "tip": "no-such-tip" }));
    assert_eq!(ok(&mut server, "brush_set", json!({}))["brush"], before, "the brush is as it was");
    let after = ok(&mut server, "brush_set", json!({ "size": 0.37 }))["brush"].clone();
    assert_ne!(after, before, "a good call still changes it");
}

/// QA 2026-11: numbers the document cannot hold were accepted. `1e39` became infinity, saved as
/// `null`; a zero projection scale saved fine. Either way the project then failed to open.
#[test]
fn out_of_range_numbers_are_refused_before_they_reach_the_project() {
    let dir = TempDir::new("numbers");
    let mut server = Server::new();
    sample(&mut server);
    let e = fails(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body", "fill": { "roughness": 1e39 } }));
    assert!(e.contains("fill.roughness"), "{e}");
    ok(&mut server, "layer_add", json!({ "type": "fill", "name": "F", "texture_set": "Body" }));
    let e = fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "transform3": { "offset": [0.0, 0.0, 0.0], "rotation_deg": [0.0, 0.0, 0.0], "scale": [0.0, 1.0, 1.0] } } }));
    assert!(e.contains("out of range"), "{e}");
    let e = fails(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "backface": { "angle_deg": 200.0, "hardness": 1.0 } } }));
    assert!(e.contains("out of range"), "{e}");
    ok(&mut server, "fill_set", json!({ "layer": "F", "texture_set": "Body", "projection": { "mode": "planar", "transform3": { "offset": [0.0, 0.0, 0.0], "rotation_deg": [0.0, 0.0, 0.0], "scale": [0.5, 1.0, 1.0] } } }));
    // Nothing refused reached the document: it saves and opens again.
    let file = dir.join("numbers.subcraft");
    ok(&mut server, "project_save", json!({ "path": file }));
    ok(&mut server, "project_open", json!({ "path": file }));
    assert!(layer_names(&mut server, "Body").contains(&"F".to_string()));
}

/// QA 2026-11: a stroke to a far or infinite point ran until the server ran out of memory, and a
/// bad point in a later stroke left the earlier strokes painted behind the error.
#[test]
fn strokes_to_far_points_are_refused_without_painting_anything() {
    let mut server = Server::new();
    sample(&mut server);
    ok(&mut server, "layer_add", json!({ "type": "paint", "name": "P", "texture_set": "Body" }));
    let steps = ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len();
    for far in [json!(1e30), json!(5000.0), json!(-3.0)] {
        let e = fails(&mut server, "paint_stroke", json!({ "layer": "P", "texture_set": "Body", "points": [[0.5, 0.5], [far, 0.5]] }));
        assert!(e.contains("out of range"), "{e}");
    }
    let e = fails(&mut server, "paint_stroke", json!({ "layer": "P", "texture_set": "Body", "strokes": [[[0.4, 0.5], [0.6, 0.5]], [[0.4, 0.6], [9.0, 0.6]]] }));
    assert!(e.contains("out of range"), "{e}");
    assert_eq!(ok(&mut server, "history", json!({}))["entries"].as_array().unwrap().len(), steps, "nothing was painted");
}

/// QA 2026-11: pen_path's `width` was both the line width and, in space view, the width of the
/// rendered image: a line width of 0.01 was refused as an image size.
#[test]
fn a_view_space_pen_path_takes_its_image_size_apart_from_its_line_width() {
    let mut server = Server::new();
    sample(&mut server);
    let picked = ok(&mut server, "pick", json!({ "width": 512, "height": 512, "points": [[256, 256]] }));
    assert_eq!(picked["points"][0]["hit"], json!(true), "{picked}");
    let path = ok(&mut server, "pen_path", json!({ "space": "view", "view_width": 512, "height": 512, "width": 0.01, "points": [[250, 256], [262, 256]] }));
    let width = path["path"]["width"].as_f64().unwrap();
    assert!((width - 0.01).abs() < 1e-6, "the line width asked for: {path}");
}

/// QA 2026-11: export padding -3 or 2.5 became 8 texels silently, and part ids or padding beyond
/// u32 wrapped round (2^32 + 1 selected part 1).
#[test]
fn padding_and_part_ids_outside_their_range_are_refused() {
    let dir = TempDir::new("padding");
    let mut server = Server::new();
    sample(&mut server);
    for bad in [json!(-3), json!(2.5), json!(4294967304u64)] {
        let e = fails(&mut server, "export_textures", json!({ "dir": dir.join("out"), "padding": bad }));
        assert!(e.contains("padding"), "{e}");
    }
    assert!(!std::path::Path::new(&dir.join("out")).exists(), "nothing was exported");
    ok(&mut server, "layer_add", json!({ "type": "paint", "name": "P", "texture_set": "Body" }));
    for bad in [json!(4294967297u64), json!(-1), json!(1.5)] {
        let e = fails(&mut server, "layer_set_parts", json!({ "layer": "P", "texture_set": "Body", "parts": [bad] }));
        assert!(e.contains("part ids"), "{e}");
    }
}

/// QA 2026-11: project_new dropped an unsupported resolution silently: the sample stayed at
/// 1024 and the call reported success.
#[test]
fn project_new_refuses_an_unsupported_resolution() {
    let mut server = Server::new();
    let e = fails(&mut server, "project_new", json!({ "model_path": "sample", "resolution": 300 }));
    assert!(e.contains("resolution"), "{e}");
    let e = fails(&mut server, "project_new", json!({ "model_path": "no-such-model.obj", "resolution": 3000 }));
    assert!(e.contains("resolution"), "refused before the model is read: {e}");
    let info = ok(&mut server, "project_new", json!({ "model_path": "sample", "resolution": 512 }));
    assert!(info.to_string().contains("\"resolution\":512"), "{info}");
}

#[test]
fn a_server_whose_parent_changed_is_an_orphan() {
    use crate::lifecycle::orphaned;
    assert!(orphaned(4242, 1), "re-parented to init");
    assert!(orphaned(4242, 977), "re-parented to a subreaper");
    assert!(!orphaned(4242, 4242), "parent still there");
    assert!(!orphaned(1, 1), "started under init: nothing to watch");
}
