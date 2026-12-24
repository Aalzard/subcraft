//! Which processor `bake_mesh_maps` asks for. A stand-in ray backend that refuses all work shows
//! in the bake summary as `CPU (GPU failed: ...)`, so these run the same with or without a GPU.
//! The real server on a real GPU is covered by `tests/gpu_bake_server.rs`.

use std::sync::Arc;

use serde_json::{Value, json};
use subcraft_app::Session;
use subcraft_mesh::Bvh;
use subcraft_mesh::ray_batch::{BatchControl, RayBatchBackend, RayBatchError, RayMode, RayTexel, register_ray_backend};

use crate::script;
use crate::server::Server;

const REFUSED: &str = "stand-in refuses";

struct Refusing;

impl RayBatchBackend for Refusing {
    fn description(&self) -> String {
        "stand-in".into()
    }
    fn run(&self, _: &Bvh, _: Option<&[u32]>, _: usize, _: &(dyn Fn(usize) -> RayTexel + Sync), _: u32, _: RayMode, _: &dyn BatchControl) -> Result<Vec<f32>, RayBatchError> {
        Err(RayBatchError::Unsupported(REFUSED.into()))
    }
}

/// The registry is process-wide; every test here registers the same stand-in.
fn register_stand_in() {
    register_ray_backend(|| Some(Arc::new(Refusing)));
}

/// Bake AO on the sample crate and return the job summary (which path made the map).
fn bake_summary(extra: Value) -> String {
    let mut server = Server::new();
    let r = server.call("project_new", json!({ "model_path": "sample", "resolution": 256 }));
    assert_eq!(r["isError"], json!(false), "{r}");
    let mut args = json!({ "maps": ["ambient_occlusion"], "size": 64, "ao_samples": 4 });
    args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let r = server.call("bake_mesh_maps", args);
    assert_eq!(r["isError"], json!(false), "{r}");
    let body: Value = serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["result"][0]["baked_maps"], json!(["ambient_occlusion"]), "{body}");
    body["jobs"][0]["summary"].as_str().unwrap().to_string()
}

#[test]
fn a_bake_asks_for_the_gpu_and_finishes_on_the_cpu_when_it_refuses() {
    register_stand_in();
    let summary = bake_summary(json!({}));
    assert!(summary.contains("on CPU (GPU failed") && summary.contains(REFUSED), "{summary}");
}

#[test]
fn use_gpu_false_keeps_the_bake_on_the_cpu() {
    register_stand_in();
    let summary = bake_summary(json!({ "use_gpu": false }));
    assert!(summary.ends_with("on CPU"), "{summary}");
}

/// The app turns GPU baking off in safe mode's aftermath or by preference, which a plugin script
/// cannot see: it stays on the CPU unless the script asks for the GPU.
#[test]
fn a_plugin_inside_the_app_bakes_on_the_cpu_unless_it_asks() {
    register_stand_in();
    let bake = |extra: &str| {
        let source = format!(r#"let r = tool("bake_mesh_maps", #{{ maps: ["ambient_occlusion"], size: 64, ao_samples: 4{extra} }}); print(r.jobs[0].summary);"#);
        let (_, outcome) = script::run_on_session(Session::new(subcraft_mesh::primitives::cube(1.0), 64), &source);
        assert!(outcome.ok(), "{:?}", outcome.error);
        outcome.output[0].clone()
    };
    let default = bake("");
    assert!(default.ends_with("on CPU"), "{default}");
    let asked = bake(", use_gpu: true");
    assert!(asked.contains(REFUSED), "{asked}");
}
