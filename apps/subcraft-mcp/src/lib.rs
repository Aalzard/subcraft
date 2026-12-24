//! `subcraft-mcp`: a Model Context Protocol server over stdio that drives the SubCraft engine
//! headlessly (no window). Each request is one JSON-RPC message per line on stdin; responses go
//! to stdout. Nothing else may write to stdout, so diagnostics go to stderr.
//!
//! The server holds one open project (a [`subcraft_app::Session`]). Every edit goes through the
//! same undoable commands the desktop app uses, and the saved `.subcraft` file opens in the app.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

mod describe;
mod paths;
mod params;
mod render;
pub mod script;
pub mod server;
mod tools;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod bake_gpu_tests;

const PROTOCOL_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "SubCraft is a 3D texture painting app (Substance Painter style). This server runs its engine \
headlessly on one open project. Typical flow: project_new (from a model) or project_open -> bake_mesh_maps (needed by \
smart materials, edge/cavity masks) -> add layers / apply shelf materials / masks / paint -> render_preview to look at the \
result -> project_save -> export_textures. Layers are listed top first. Layer and texture-set arguments accept the id or \
the exact name. Colors for base_color/emissive accept '#rrggbb' or [r,g,b] in sRGB 0..1. Paths may be Windows paths \
(D:\\\\models\\\\a.fbx). Every edit is undoable (undo / redo).";

/// Write one message to stdout (the only writer: replies and progress notifications).
fn send(msg: &Value) -> bool {
    let text = serde_json::to_string(msg).unwrap_or_else(|_| "{}".into());
    let mut out = std::io::stdout().lock();
    writeln!(out, "{text}").and_then(|_| out.flush()).is_ok()
}

/// MCP progress notifications for the running tool call, when the client asked for them
/// (`params._meta.progressToken`).
pub mod progress {
    use serde_json::{Value, json};
    use std::sync::Mutex;

    static TOKEN: Mutex<Option<Value>> = Mutex::new(None);

    pub fn set(token: Option<Value>) {
        *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = token;
    }

    /// `progress` out of `total` (e.g. 0.42 of 1.0), with a short status message. A client that
    /// is gone (stdout closed) ends the server here, in the middle of a long bake or export,
    /// instead of leaving it running as an orphan until the call finishes.
    pub fn report(progress: f64, total: f64, message: &str) {
        let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(token) = token {
            let sent = super::send(&json!({
                "jsonrpc": "2.0",
                "method": "notifications/progress",
                "params": { "progressToken": token, "progress": progress, "total": total, "message": message },
            }));
            if !sent {
                super::lifecycle::exit("the client closed stdout");
            }
        }
    }
}

/// Ending the server process cleanly (issue #805): no orphan left behind when the client dies,
/// and no exit that hangs on a graphics driver.
pub mod lifecycle {
    use std::time::Duration;

    /// How long the orderly shutdown (dropping the project and the GPU device) may take before
    /// the process ends anyway.
    pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

    /// End the process now: the client is gone, nobody can read a reply.
    pub fn exit(why: &str) -> ! {
        eprintln!("[subcraft-mcp] exiting: {why}");
        std::process::exit(0)
    }

    /// Whether a process whose parent was `started_with` lost it: the parent id changes when the
    /// parent dies (the child is re-parented to init or a subreaper).
    pub fn orphaned(started_with: u32, now: u32) -> bool {
        started_with > 1 && now != started_with
    }

    /// Unix: a background thread that ends the server once its parent process (the MCP client)
    /// has died, even during a long tool call that is not reading stdin. A client killed with
    /// SIGKILL never closes the pipes in a way the server notices while it is busy.
    pub fn watch_parent() {
        #[cfg(unix)]
        {
            let parent = std::os::unix::process::parent_id();
            if parent <= 1 {
                return;
            }
            let _ = std::thread::Builder::new().name("subcraft-mcp parent watch".into()).spawn(move || loop {
                std::thread::sleep(Duration::from_millis(500));
                if orphaned(parent, std::os::unix::process::parent_id()) {
                    exit("the client process ended");
                }
            });
        }
    }

    /// After `grace` the process ends whatever the main thread is doing (a driver blocking in
    /// device teardown, a background job that does not stop).
    pub fn exit_after(grace: Duration) {
        let _ = std::thread::Builder::new().name("subcraft-mcp shutdown".into()).spawn(move || {
            std::thread::sleep(grace);
            exit("shutdown took too long");
        });
    }
}

/// Let `bake_mesh_maps` cast its rays on the GPU (ADR-0039). Called once when the process starts;
/// the device is created by the first bake that wants it, so a server that never bakes opens none.
/// A software adapter (lavapipe on a machine without a GPU) does not count: the CPU baker runs.
/// GPU compositing (ADR-0044) is not registered: this is about baking, and on an Apple M5 Max its
/// whole-set edits measured no faster than the CPU.
pub(crate) fn register_gpu_baking() {
    subcraft_mesh::ray_batch::register_ray_backend(subcraft_render::ray_bake::create_hardware_backend);
}

/// The MCP server loop: JSON-RPC over stdin / stdout until stdin closes.
pub fn run_stdio() {
    lifecycle::watch_parent();
    register_gpu_baking();
    let mut server = server::Server::new();
    let mut stdin = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        match stdin.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if let Some(reply) = reply_to_line(&mut server, &line)
            && !send(&reply) {
                break;
            }
    }
    // stdin closed (the client is done) or stdout broke: stop the project's background work and
    // release the GPU, within a deadline.
    lifecycle::exit_after(lifecycle::SHUTDOWN_GRACE);
    server.shutdown();
}

/// The reply to one line of stdin, `None` when it needs none. A line that is not UTF-8 used to
/// end the server (the line reader stops on it); a message that is not an object, and an empty
/// batch, got no reply at all, leaving the client waiting.
fn reply_to_line(server: &mut server::Server, line: &[u8]) -> Option<Value> {
    let line = match std::str::from_utf8(line) {
        Ok(l) => l.trim(),
        Err(e) => return Some(error_reply(Value::Null, -32700, &format!("parse error: the line is not UTF-8 ({e})"))),
    };
    if line.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(line) {
        Ok(Value::Array(batch)) if batch.is_empty() => Some(error_reply(Value::Null, -32600, "invalid request: empty batch")),
        Ok(Value::Array(batch)) => {
            let out: Vec<Value> = batch.into_iter().filter_map(|m| handle_any(server, m)).collect();
            (!out.is_empty()).then_some(Value::Array(out))
        }
        Ok(msg) => handle_any(server, msg),
        Err(e) => Some(error_reply(Value::Null, -32700, &format!("parse error: {e}"))),
    }
}

/// [`handle`], answering a message that is not a JSON object with an Invalid Request error.
fn handle_any(server: &mut server::Server, msg: Value) -> Option<Value> {
    if msg.is_object() {
        handle(server, msg)
    } else {
        Some(error_reply(Value::Null, -32600, "invalid request: a message must be a JSON object"))
    }
}

/// Answer one JSON-RPC message; `None` for notifications and responses.
fn handle(server: &mut server::Server, msg: Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_string();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications (initialized, cancelled, ...) need no reply
    if method.is_empty() {
        return None; // a response to something we never send
    }
    let result = match method.as_str() {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSIONS[1]);
            let version = PROTOCOL_VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(PROTOCOL_VERSIONS[1]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "subcraft", "title": "SubCraft", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools::definitions() })),
        "tools/call" => 'call: {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            // MCP reports an unknown tool as a protocol error (-32602), not as a tool result
            // the model reads as the tool having run and failed.
            if !tools::definitions().iter().any(|d| d["name"] == json!(name)) {
                break 'call Err((-32602, format!("unknown tool: `{name}`")));
            }
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            progress::set(params.get("_meta").and_then(|m| m.get("progressToken")).cloned());
            let result = server.call(&name, args);
            progress::set(None);
            Ok(result)
        }
        "resources/list" => Ok(json!({ "resources": [] })),
        "prompts/list" => Ok(json!({ "prompts": [] })),
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err((code, message)) => error_reply(id, code, &message),
    })
}

fn error_reply(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}
