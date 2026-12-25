//! Packs `web/dist` for the `embed-web` feature; without it there is nothing to do.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(web_packed)");
    #[cfg(feature = "embed-web")]
    web::pack();
}

#[cfg(feature = "embed-web")]
mod web {
    use std::fmt::Write as _;
    use std::fs;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use sha2::{Digest, Sha256};

    const DIST: &str = "../../web/dist";

    /// Writes `$OUT_DIR/web_assets.rs`, a table of every file sorted by path, next to the bytes
    /// it includes, and sets `cfg(web_packed)`. Debug builds get neither: they read the folder at
    /// run time, so they need no rebuild after a frontend build.
    pub fn pack() {
        let dist = Path::new(DIST);
        assert!(
            dist.is_dir(),
            "feature `embed-web` needs web/dist: run `npm run build` in web/ (an empty folder is enough for clippy)"
        );
        if env("PROFILE") != "release" {
            return;
        }
        println!("cargo:rustc-cfg=web_packed");
        // Cargo scans a directory recursively.
        println!("cargo:rerun-if-changed={DIST}");

        let mut files = Vec::new();
        walk(dist, "", &mut files);
        files.sort();

        let out = PathBuf::from(env("OUT_DIR"));
        let blobs = out.join("web_assets");
        if blobs.exists() {
            fs::remove_dir_all(&blobs).expect("clear packed web assets");
        }
        fs::create_dir_all(&blobs).expect("create folder for packed web assets");

        let mut table = String::from("&[\n");
        for (index, (name, path)) in files.iter().enumerate() {
            let raw = fs::read(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let sha256: [u8; 32] = Sha256::digest(&raw).into();
            let packed = gzip(&raw);
            // Fonts and images are compressed already: not worth unpacking for a few bytes.
            let gzip = packed.len() < raw.len() / 10 * 9;
            let data = if gzip { &packed } else { &raw };
            fs::write(blobs.join(index.to_string()), data).expect("write packed web asset");
            writeln!(
                table,
                "Packed {{ path: {name:?}, sha256: {sha256:?}, raw_len: {}, gzip: {gzip}, \
                 data: include_bytes!(\"web_assets/{index}\") }},",
                raw.len(),
            )
            .expect("write to a string");
        }
        table.push_str("]\n");
        fs::write(out.join("web_assets.rs"), table).expect("write web asset table");
    }

    /// Collects `(URL path, file)` pairs.
    fn walk(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) {
        let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display()));
        for entry in entries {
            let path = entry.expect("read web/dist entry").path();
            let name = path.file_name().and_then(|n| n.to_str());
            let name = name.unwrap_or_else(|| panic!("{} is not UTF-8", path.display()));
            let name = format!("{prefix}{name}");
            if path.is_dir() {
                walk(&path, &format!("{name}/"), files);
            } else {
                files.push((name, path));
            }
        }
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
        encoder.write_all(data).expect("compress in memory");
        encoder.finish().expect("compress in memory")
    }

    fn env(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|e| panic!("{name}: {e}"))
    }
}
