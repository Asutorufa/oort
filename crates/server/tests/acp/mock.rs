//! The scripted agent, for the suites that need one.

use std::path::PathBuf;

use serde_json::Value;

/// The mock agent binary (another package's binary: built on demand next to this test).
pub(crate) fn mock_bin() -> PathBuf {
    let find = || {
        let exe = std::env::current_exe().unwrap();
        exe.ancestors()
            .map(|d| d.join("oort-acp-mock"))
            .find(|p| p.is_file())
    };
    if let Some(bin) = find() {
        return bin;
    }
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "-p", "oort-acp", "--bin", "oort-acp-mock"])
        .status()
        .unwrap();
    assert!(status.success(), "building oort-acp-mock failed");
    find().expect("oort-acp-mock next to the test binary")
}

pub(crate) fn assistant_text(d: &Value) -> String {
    d["raw"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "assistant")
        .flat_map(|m| m["content"].as_array().unwrap().clone())
        .filter_map(|p| p["text"].as_str().map(str::to_string))
        .collect::<Vec<_>>()
        .join("")
}
