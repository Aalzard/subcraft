//! The real `subcraft-mcp` process bakes on the GPU, over stdio and with `--script`. Without a
//! graphics adapter the same calls must finish on the CPU.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

const SERVER: &str = env!("CARGO_BIN_EXE_subcraft-mcp");

#[track_caller]
fn assert_path(summary: &str) {
    if subcraft_render::headless::device().is_some() {
        assert!(summary.contains("on GPU ("), "{summary}");
    } else {
        eprintln!("no adapter: checking the CPU fallback only");
        assert!(summary.ends_with("on CPU"), "{summary}");
    }
}

#[test]
fn the_stdio_server_bakes_on_the_gpu() {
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
    assert_path(body["jobs"][0]["summary"].as_str().unwrap());
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_headless_script_bakes_on_the_gpu() {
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
    assert_path(String::from_utf8_lossy(&out.stdout).trim());
}
