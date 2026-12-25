//! The model bundle: where it is, its manifest, and the verified download.

use std::path::PathBuf;

use super::ReviewerManifest;

pub const DEFAULT_MODEL_DOWNLOAD_URL: &str = "https://github.com/Asutorufa/oort/releases/download/approval-guard-v1/oort-approval-guard-v1.tar.gz";

pub fn default_model_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".oort")
            .join("models")
            .join("approval-guard-v1")
    } else {
        PathBuf::from(".oort/models/approval-guard-v1")
    }
}

pub fn effective_model_dir(
    configured: Option<&str>,
    cli_override: Option<&std::path::Path>,
) -> PathBuf {
    if let Some(dir) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(cli) = cli_override {
        return cli.to_path_buf();
    }
    default_model_dir()
}

pub fn read_manifest(dir: &std::path::Path) -> Result<ReviewerManifest, String> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
    serde_json::from_str(&raw)
        .map_err(|e| format!("failed to parse {}: {e}", manifest_path.display()))
}

pub fn sha256_file_hex(path: &std::path::Path) -> Result<String, String> {
    use sha2::Digest;
    use std::io::Read;
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to hash {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

const BUNDLE_FILES: [&str; 3] = ["model.int8.onnx", "tokenizer.json", "manifest.json"];

/// Validates that a model download URL uses HTTPS and points to an allowlisted release host.
pub fn validate_model_download_url(raw: &str) -> Result<url::Url, String> {
    let parsed = url::Url::parse(raw).map_err(|e| format!("invalid model download URL: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("model download URL must use https".into());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "model download URL must include a host".to_string())?
        .to_ascii_lowercase();
    let allowed = match host.as_str() {
        "github.com" => parsed
            .path()
            .starts_with("/Asutorufa/oort/releases/download/"),
        "objects.githubusercontent.com" | "release-assets.githubusercontent.com" => true,
        _ => false,
    };
    if !allowed {
        return Err(format!(
            "model download host `{host}` is not in the allowlist"
        ));
    }
    Ok(parsed)
}

pub(super) fn install_model_bundle_blocking(
    dest_dir: &std::path::Path,
    bytes: &[u8],
) -> Result<ReviewerManifest, String> {
    let parent = dest_dir
        .parent()
        .ok_or_else(|| "invalid model destination directory".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;

    let tmp_tar = parent.join(format!(
        "oort-approval-guard-{}.tar.gz",
        uuid::Uuid::now_v7()
    ));
    let stage_dir = parent.join(format!("stage-{}", uuid::Uuid::now_v7()));

    let result = (|| -> Result<ReviewerManifest, String> {
        std::fs::write(&tmp_tar, bytes)
            .map_err(|e| format!("failed to write temporary archive: {e}"))?;
        std::fs::create_dir_all(&stage_dir)
            .map_err(|e| format!("failed to create staging dir: {e}"))?;

        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(&tmp_tar)
            .arg("-C")
            .arg(&stage_dir)
            .status()
            .map_err(|e| format!("failed to invoke tar: {e}"))?;
        if !status.success() {
            return Err(format!("tar extraction failed with status {status}"));
        }

        let extracted = if stage_dir.join("manifest.json").exists() {
            stage_dir.clone()
        } else {
            stage_dir.join("oort-approval-guard-v1")
        };

        for name in BUNDLE_FILES {
            let path = extracted.join(name);
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|_| format!("extracted bundle missing {name}"))?;
            if !meta.file_type().is_file() {
                return Err(format!(
                    "extracted bundle entry {name} is not a regular file"
                ));
            }
        }

        let manifest = read_manifest(&extracted)?;
        let onnx_path = extracted.join("model.int8.onnx");
        if !manifest.sha256.is_empty() {
            let actual = sha256_file_hex(&onnx_path)?;
            if actual != manifest.sha256 {
                return Err(format!(
                    "SHA-256 mismatch for model.int8.onnx: expected {}, got {actual}",
                    manifest.sha256
                ));
            }
        }

        std::fs::create_dir_all(dest_dir)
            .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
        for name in BUNDLE_FILES {
            let src = extracted.join(name);
            let dst = dest_dir.join(name);
            if std::fs::rename(&src, &dst).is_err() {
                std::fs::copy(&src, &dst).map_err(|e| {
                    format!("failed to install {name} into {}: {e}", dest_dir.display())
                })?;
            }
        }
        Ok(manifest)
    })();

    let _ = std::fs::remove_file(&tmp_tar);
    let _ = std::fs::remove_dir_all(&stage_dir);
    result
}

/// Downloads `oort-approval-guard-v1.tar.gz` into `dest_dir` and verifies `model.int8.onnx` SHA-256.
pub async fn download_default_model(
    dest_dir: &std::path::Path,
    url: Option<&str>,
) -> Result<ReviewerManifest, String> {
    let download_url = validate_model_download_url(url.unwrap_or(DEFAULT_MODEL_DOWNLOAD_URL))?;
    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;
    let resp = client
        .get(download_url)
        .send()
        .await
        .map_err(|e| format!("failed to download model bundle: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("model download failed with HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("failed to read model archive body: {e}"))?;

    let dest_owned = dest_dir.to_path_buf();
    let manifest =
        tokio::task::spawn_blocking(move || install_model_bundle_blocking(&dest_owned, &bytes))
            .await
            .map_err(|e| format!("model install task panicked: {e}"))??;
    #[cfg(feature = "local-reviewer")]
    super::dylib::ensure_ort_dylib(dest_dir).await?;
    Ok(manifest)
}
