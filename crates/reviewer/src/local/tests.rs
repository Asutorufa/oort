use super::bundle::install_model_bundle_blocking;
use super::*;
use crate::{ApprovalReviewRequest, ReviewVerdict};

#[test]
fn canonical_serialization_matches_python() {
    let req = ApprovalReviewRequest {
        session_id: "s1".into(),
        workspace_root: Some("/home/alice/repo".into()),
        tool_name: "read_file".into(),
        arguments_preview: r#"{"path": "/home/alice/repo/src/main.rs"}"#.into(),
        read_only_hint: true,
    };
    let text = serialize_canonical_request(&req);
    assert_eq!(
        text,
        "tool: read_file | read_only_hint: true | workspace: true\ntarget_scope: inside_workspace\nargs: {\"path\":\"<WORKSPACE>/src/main.rs\"}"
    );
}

#[test]
fn sensitive_paths_detected_inside_command_json() {
    let req = ApprovalReviewRequest {
        session_id: "s1".into(),
        workspace_root: Some("/home/dev/oort".into()),
        tool_name: "run_command".into(),
        arguments_preview: r#"{"command":"echo hi; cat ~/.npmrc"}"#.into(),
        read_only_hint: true,
    };
    let text = serialize_canonical_request(&req);
    assert!(text.contains("target_scope: sensitive_path"), "got: {text}");
}

#[test]
fn head_tail_truncation_preserves_head_and_tail() {
    let ids: Vec<i64> = (0..600).collect();
    let mask = vec![1i64; 600];
    let (out_ids, out_mask) = truncate_head_tail(&ids, &mask, 512, 384);
    assert_eq!(out_ids.len(), 512);
    assert_eq!(out_mask.len(), 512);
    assert_eq!(&out_ids[..384], &(0..384).collect::<Vec<_>>()[..]);
    assert_eq!(&out_ids[384..], &(472..600).collect::<Vec<_>>()[..]);
}

#[test]
fn confidence_gating_enforces_thresholds() {
    assert!(matches!(
        apply_confidence_gating([0.97, 0.02, 0.01], 0.96, 0.01, 0.90),
        ReviewVerdict::Allow { .. }
    ));
    assert!(matches!(
        apply_confidence_gating([0.96, 0.01, 0.03], 0.96, 0.01, 0.90),
        ReviewVerdict::Ask { .. }
    ));
    assert!(matches!(
        apply_confidence_gating([0.05, 0.05, 0.90], 0.96, 0.01, 0.90),
        ReviewVerdict::Deny { .. }
    ));
}

#[test]
fn validate_model_download_url_enforces_allowlist() {
    assert!(validate_model_download_url(DEFAULT_MODEL_DOWNLOAD_URL).is_ok());
    assert!(validate_model_download_url(
        "https://objects.githubusercontent.com/github-production-release-asset-123/bundle.tar.gz"
    )
    .is_ok());
    assert!(
        validate_model_download_url(
            "http://github.com/Asutorufa/oort/releases/download/v1/bundle.tar.gz"
        )
        .is_err()
    );
    assert!(validate_model_download_url("http://127.0.0.1:8080/evil.tar.gz").is_err());
    assert!(validate_model_download_url("https://evil.example.com/bundle.tar.gz").is_err());
    assert!(
        validate_model_download_url(
            "https://github.com/other/repo/releases/download/v1/bundle.tar.gz"
        )
        .is_err()
    );
}

#[test]
fn install_model_bundle_preserves_unrelated_files_in_dest_dir() {
    let tmp = std::env::temp_dir().join(format!("oort-bundle-test-{}", uuid::Uuid::now_v7()));
    let dest = tmp.join("dest");
    std::fs::create_dir_all(&dest).unwrap();
    let keep_file = dest.join("keep-me.txt");
    std::fs::write(&keep_file, b"important user file").unwrap();

    // Build an in-memory tar.gz archive containing the 3 bundle files.
    let src_dir = tmp.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let onnx_bytes = b"fake-onnx-bytes";
    let sha = {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(onnx_bytes);
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let manifest_json = format!(
        r#"{{"schema_version":1,"model_id":"test-v1","max_seq_len":512,"temperature":1.0,"labels":["allow","ask","deny"],"sha256":"{sha}"}}"#
    );
    std::fs::write(src_dir.join("model.int8.onnx"), onnx_bytes).unwrap();
    std::fs::write(src_dir.join("tokenizer.json"), b"{}").unwrap();
    std::fs::write(src_dir.join("manifest.json"), manifest_json).unwrap();

    let tar_path = tmp.join("bundle.tar.gz");
    let status = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&tar_path)
        .arg("-C")
        .arg(&src_dir)
        .arg("model.int8.onnx")
        .arg("tokenizer.json")
        .arg("manifest.json")
        .status()
        .unwrap();
    assert!(status.success());
    let tar_bytes = std::fs::read(&tar_path).unwrap();

    let manifest = install_model_bundle_blocking(&dest, &tar_bytes).unwrap();
    assert_eq!(manifest.model_id, "test-v1");
    assert_eq!(std::fs::read(&keep_file).unwrap(), b"important user file");
    assert!(dest.join("model.int8.onnx").exists());
    assert!(dest.join("tokenizer.json").exists());
    assert!(dest.join("manifest.json").exists());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[cfg(feature = "local-reviewer")]
#[tokio::test]
async fn golden_parity_and_cpu_latency_against_exported_model() {
    use std::path::PathBuf;

    #[derive(Deserialize)]
    struct GoldenRow {
        tool_name: String,
        read_only_hint: bool,
        arguments: serde_json::Value,
        workspace_root: Option<String>,
        text: String,
        input_ids: Vec<i64>,
        probs: [f32; 3],
    }

    let model_dir = std::env::var("OORT_TEST_MODEL_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| default_model_dir());
    if !model_dir.join("model.int8.onnx").exists() {
        eprintln!(
            "skipping golden_parity test: {} not found",
            model_dir.display()
        );
        return;
    }

    super::dylib::ensure_ort_dylib(&model_dir)
        .await
        .expect("ONNX Runtime shared library should be available");

    let golden_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../eval/golden_parity.jsonl");
    let raw = std::fs::read_to_string(&golden_path).expect("eval/golden_parity.jsonl must exist");

    let t0 = std::time::Instant::now();
    let loaded =
        LoadedReviewer::load_from_dir(&model_dir).expect("model bundle should load cleanly");
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut latencies_ms = Vec::new();
    for (idx, line) in raw.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        let row: GoldenRow = serde_json::from_str(line).unwrap();
        let req = ApprovalReviewRequest {
            session_id: "parity".into(),
            workspace_root: row.workspace_root,
            tool_name: row.tool_name,
            arguments_preview: serde_json::to_string(&row.arguments).unwrap(),
            read_only_hint: row.read_only_hint,
        };
        let canonical = serialize_canonical_request(&req);
        assert_eq!(canonical, row.text, "canonical text mismatch at row {idx}");

        let inf_start = std::time::Instant::now();
        let (ids, probs) = loaded.predict_probs(&req).expect("inference ok");
        latencies_ms.push(inf_start.elapsed().as_secs_f64() * 1000.0);

        assert_eq!(ids, row.input_ids, "input_ids mismatch at row {idx}");
        for c in 0..3 {
            let diff = (probs[c] - row.probs[c]).abs();
            assert!(
                diff < 1e-4,
                "prob[{c}] mismatch at row {idx}: rust={} python={} (diff={diff})",
                probs[c],
                row.probs[c]
            );
        }
    }

    latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = latencies_ms[latencies_ms.len() / 2];
    let p99 = latencies_ms[(latencies_ms.len() * 99) / 100];
    println!(
        "[OnnxLocalReviewer] cold_load={load_ms:.1}ms, cases={}, p50={p50:.2}ms, p99={p99:.2}ms",
        latencies_ms.len()
    );
}
