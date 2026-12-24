//! The real `subcraft-mcp` process bakes on the GPU, over stdio and with `--script`. Without a
//! hardware GPU (no adapter, or a software one such as lavapipe) the same calls must bake on the
//! CPU. One test runs both in turn: lavapipe can crash when several devices are created at once.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use subcraft_render::headless;

const SERVER: &str = env!("CARGO_BIN_EXE_subcraft-mcp");

#[track_caller]
fn assert_path(summary: &str, hardware: bool) {
    if hardware {
        assert!(summary.contains("on GPU ("), "{summary}");
    } else {
        assert!(summary.ends_with("on CPU") && !summary.contains("GPU"), "{summary}");
    }
}

#[test]
fn the_server_bakes_on_a_hardware_gpu_and_otherwise_on_the_cpu() {
    let hardware = headless::secondary_adapter().is_some_and(|(_, a)| headless::is_hardware(a.get_info().device_type));
    if !hardware {
        eprintln!("no hardware GPU: checking that the CPU bakes");
    }
    assert_path(&stdio_bake(), hardware);
    assert_path(&script_bake(), hardware);
}

/// Bake AO through the stdio server and return the job summary.
fn stdio_bake() -> String {
    let mut child = Command::new(SERVER).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut call = |name: &str, args: Value| -> Value {
        writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } })).unwrap();
        let reply: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(reply["result"]["isError"], json!(false), "{reply}");
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    call("project_new", json!({ "model_path": "sample", "resolution": 256 }));
    let args = json!({ "maps": ["ambient_occlusion"], "size": 128 });
    let body = call("bake_mesh_maps", args);
    drop(stdin);
    assert!(child.wait().unwrap().success());
    body["jobs"][0]["summary"].as_str().unwrap().to_string()
}

/// Bake AO with `--script` and return the job summary.
fn script_bake() -> String {
    let dir = std::env::temp_dir().join(format!("subcraft-mcp-gpu-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bake.rhai");
    std::fs::write(&file, r#"
        tool("project_new", #{ model_path: "sample", resolution: 256 });
        let r = tool("bake_mesh_maps", #{ maps: ["ambient_occlusion"], size: 128 });
        print(r.jobs[0].summary);
    "#).unwrap();
    let out = Command::new(SERVER).arg("--script").arg(&file).output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
