//! File contents, as streams.

use oort_node_proto::client::IncomingStream;
use oort_node_proto::{ErrorCode, RemoteError, StreamExit, StreamInfo};
use tokio::io::AsyncReadExt;

use crate::roots::{Policy, io_error};

pub async fn read(
    policy: &Policy,
    root: &str,
    rel: &str,
    max_bytes: Option<u64>,
    for_write: bool,
    mut stream: IncomingStream,
) {
    let opened = async {
        let root = policy.root(root)?;
        let path = if for_write {
            policy.writable(&root, rel)?
        } else {
            policy.existing(&root, rel)?
        };
        let meta = tokio::fs::metadata(&path)
            .await
            .map_err(|e| io_error(rel, &e))?;
        // Opening a named pipe would wait for its writer.
        if !meta.is_file() {
            return Err(RemoteError::failed(format!("{rel}: not a regular file")));
        }
        let file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| io_error(rel, &e))?;
        Ok((file, meta.len()))
    };
    let (file, size) = match opened.await {
        Ok(v) => v,
        Err(e) => return stream.finish(Err(e)).await,
    };
    stream
        .opened(StreamInfo {
            size: Some(size),
            program: None,
        })
        .await;
    // Not more than announced, should the file grow meanwhile.
    let mut file = file.take(size.min(max_bytes.unwrap_or(u64::MAX)));
    let mut out = stream.take_writer();
    let sent = out.copy_from(&mut file).await;
    let result = match sent {
        Ok(_) => Ok(StreamExit::default()),
        Err(e) => Err(io_error(rel, &e)),
    };
    stream.finish(result).await;
}

pub async fn write(
    policy: &Policy,
    root: &str,
    rel: &str,
    size: u64,
    overwrite: bool,
    mut stream: IncomingStream,
) {
    let target = policy.root(root).and_then(|r| policy.writable(&r, rel));
    let path = match target {
        Ok(p) => p,
        Err(e) => return stream.finish(Err(e)).await,
    };
    stream.opened(StreamInfo::default()).await;
    let mut src = stream.take_reader();
    // Abandoned uploads fail inside: their reader reports the lost stream.
    let result = oort_workspace_fs::write_atomic(&path, size, &mut src, overwrite)
        .await
        .map(|()| StreamExit::default())
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                RemoteError::new(ErrorCode::AlreadyExists, format!("{rel} already exists"))
            }
            _ => io_error(rel, &e),
        });
    stream.finish(result).await;
}
