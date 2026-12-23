//! Dynamic ONNX Runtime shared library lookup and on-demand download for `local-reviewer`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ORT_VERSION: &str = "1.22.0";

#[cfg(target_os = "macos")]
pub const ORT_DYLIB_NAME: &str = "libonnxruntime.dylib";
#[cfg(target_os = "windows")]
pub const ORT_DYLIB_NAME: &str = "onnxruntime.dll";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const ORT_DYLIB_NAME: &str = "libonnxruntime.so";

/// Resolves the ONNX Runtime shared library path in lookup priority order:
/// `ORT_DYLIB_PATH` → `<model_dir>/<lib>` → `<exe_dir>/<lib>` → system dynamic linker.
pub fn resolve_ort_dylib(model_dir: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    let in_model_dir = model_dir.join(ORT_DYLIB_NAME);
    if in_model_dir.is_file() {
        return in_model_dir;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside_exe = dir.join(ORT_DYLIB_NAME);
        if beside_exe.is_file() {
            return beside_exe;
        }
    }
    PathBuf::from(ORT_DYLIB_NAME)
}

fn has_local_dylib(model_dir: &Path) -> bool {
    if std::env::var_os("ORT_DYLIB_PATH").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    if model_dir.join(ORT_DYLIB_NAME).is_file() {
        return true;
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
        && dir.join(ORT_DYLIB_NAME).is_file()
    {
        return true;
    }
    false
}

fn platform_archive() -> Result<(&'static str, &'static str), String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok((
            "onnxruntime-linux-x64-1.22.0.tgz",
            "onnxruntime-linux-x64-1.22.0/lib/libonnxruntime.so.1.22.0",
        ))
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Ok((
            "onnxruntime-linux-aarch64-1.22.0.tgz",
            "onnxruntime-linux-aarch64-1.22.0/lib/libonnxruntime.so.1.22.0",
        ))
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Ok((
            "onnxruntime-osx-arm64-1.22.0.tgz",
            "onnxruntime-osx-arm64-1.22.0/lib/libonnxruntime.1.22.0.dylib",
        ))
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Ok((
            "onnxruntime-osx-x86_64-1.22.0.tgz",
            "onnxruntime-osx-x86_64-1.22.0/lib/libonnxruntime.1.22.0.dylib",
        ))
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Ok((
            "onnxruntime-win-x64-1.22.0.zip",
            "onnxruntime-win-x64-1.22.0/lib/onnxruntime.dll",
        ))
    }
    #[cfg(not(any(
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )))]
    {
        Err(format!(
            "no prebuilt ONNX Runtime {ORT_VERSION} download for {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    }
}

fn install_ort_dylib_blocking(
    dest_dir: &Path,
    bytes: &[u8],
    member_path: &str,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("failed to create {}: {e}", dest_dir.display()))?;
    let dst = dest_dir.join(ORT_DYLIB_NAME);

    #[cfg(target_os = "windows")]
    {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))
            .map_err(|e| format!("failed to open ONNX Runtime zip: {e}"))?;
        let mut entry = archive
            .by_name(member_path)
            .map_err(|e| format!("ONNX Runtime archive missing {member_path}: {e}"))?;
        let tmp = dest_dir.join(format!("ort-{}.tmp", uuid::Uuid::now_v7()));
        let mut out = std::fs::File::create(&tmp)
            .map_err(|e| format!("failed to create {}: {e}", tmp.display()))?;
        std::io::copy(&mut entry, &mut out)
            .map_err(|e| format!("failed to extract {member_path}: {e}"))?;
        drop(out);
        if std::fs::rename(&tmp, &dst).is_err() {
            std::fs::copy(&tmp, &dst)
                .map_err(|e| format!("failed to install {}: {e}", dst.display()))?;
            let _ = std::fs::remove_file(&tmp);
        }
        Ok(dst)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let tmp_tgz = dest_dir.join(format!("ort-{}.tgz", uuid::Uuid::now_v7()));
        let stage_dir = dest_dir.join(format!("ort-stage-{}", uuid::Uuid::now_v7()));
        let result = (|| -> Result<PathBuf, String> {
            std::fs::write(&tmp_tgz, bytes)
                .map_err(|e| format!("failed to write temporary ONNX Runtime archive: {e}"))?;
            std::fs::create_dir_all(&stage_dir)
                .map_err(|e| format!("failed to create staging dir: {e}"))?;
            let status = std::process::Command::new("tar")
                .arg("-xzf")
                .arg(&tmp_tgz)
                .arg("-C")
                .arg(&stage_dir)
                .arg(member_path)
                .status()
                .map_err(|e| format!("failed to invoke tar: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "tar extraction of {member_path} failed with status {status}"
                ));
            }
            let src = stage_dir.join(member_path);
            if !src.is_file() {
                return Err(format!("extracted ONNX Runtime missing {}", src.display()));
            }
            if std::fs::rename(&src, &dst).is_err() {
                std::fs::copy(&src, &dst)
                    .map_err(|e| format!("failed to install {}: {e}", dst.display()))?;
            }
            Ok(dst.clone())
        })();
        let _ = std::fs::remove_file(&tmp_tgz);
        let _ = std::fs::remove_dir_all(&stage_dir);
        result
    }
}

/// Ensures the ONNX Runtime shared library is available locally, downloading the official
/// Microsoft release into `model_dir` on first use when no local copy or `ORT_DYLIB_PATH` exists.
pub async fn ensure_ort_dylib(model_dir: &Path) -> Result<PathBuf, String> {
    if has_local_dylib(model_dir) {
        return Ok(resolve_ort_dylib(model_dir));
    }
    static DOWNLOAD_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _guard = DOWNLOAD_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    if has_local_dylib(model_dir) {
        return Ok(resolve_ort_dylib(model_dir));
    }

    let (archive, member_path) = platform_archive()?;
    let url = format!(
        "https://github.com/microsoft/onnxruntime/releases/download/v{ORT_VERSION}/{archive}"
    );
    tracing::info!(url = %url, dir = %model_dir.display(), "downloading ONNX Runtime shared library");

    let client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .read_timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| format!("http client error: {e}"))?;
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("failed to download ONNX Runtime from {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "ONNX Runtime download failed with HTTP {}",
            resp.status()
        ));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("failed to read ONNX Runtime archive body: {e}"))?;

    let dest = model_dir.to_path_buf();
    let member = member_path.to_string();
    tokio::task::spawn_blocking(move || install_ort_dylib_blocking(&dest, &bytes, &member))
        .await
        .map_err(|e| format!("ONNX Runtime install task panicked: {e}"))?
}
