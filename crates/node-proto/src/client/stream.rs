use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, ready};

use bytes::{Buf, Bytes};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::mux::{Inner, chunks};
use crate::{
    CHANNEL_DATA, ControlMessage, DataFrame, ErrorCode, MAX_PAYLOAD_BYTES, RemoteError,
    STREAM_WINDOW, StreamControl, StreamExit, StreamInfo, StreamOpen,
};

/// Consumed bytes are granted back in steps of this size.
const GRANT_STEP: u32 = STREAM_WINDOW / 4;

#[derive(Debug)]
pub(super) enum Chunk {
    Data(Bytes),
    Fin,
    Error(RemoteError),
}

impl From<RemoteError> for io::Error {
    fn from(e: RemoteError) -> Self {
        let kind = match e.code {
            ErrorCode::NotFound => io::ErrorKind::NotFound,
            ErrorCode::AlreadyExists => io::ErrorKind::AlreadyExists,
            ErrorCode::Denied => io::ErrorKind::PermissionDenied,
            ErrorCode::InvalidArguments => io::ErrorKind::InvalidInput,
            ErrorCode::Unsupported => io::ErrorKind::Unsupported,
            ErrorCode::Offline => io::ErrorKind::ConnectionReset,
            ErrorCode::Cancelled | ErrorCode::Failed => io::ErrorKind::Other,
        };
        io::Error::new(kind, e)
    }
}

/// Bytes the peer sends on one channel. A lost connection is an error, never an end of file.
#[derive(Debug)]
pub struct StreamReader {
    inner: Arc<Inner>,
    id: u32,
    channel: u8,
    rx: mpsc::UnboundedReceiver<Chunk>,
    buf: Bytes,
    /// Consumed and not yet granted back.
    pending: u32,
    unacked: Arc<AtomicU32>,
    done: bool,
}

impl StreamReader {
    pub(super) fn new(
        inner: Arc<Inner>,
        id: u32,
        channel: u8,
        rx: mpsc::UnboundedReceiver<Chunk>,
        unacked: Arc<AtomicU32>,
    ) -> Self {
        Self {
            inner,
            id,
            channel,
            rx,
            buf: Bytes::new(),
            pending: 0,
            unacked,
            done: false,
        }
    }

    fn consumed(&mut self, n: usize) {
        self.pending += u32::try_from(n).unwrap_or(u32::MAX);
        if self.pending >= GRANT_STEP {
            self.unacked.fetch_sub(self.pending, Ordering::AcqRel);
            self.inner.grant(self.id, self.channel, self.pending);
            self.pending = 0;
        }
    }

    /// The next piece as it arrived; `None` at the end.
    pub async fn chunk(&mut self) -> io::Result<Option<Bytes>> {
        std::future::poll_fn(|cx| self.poll_fill(cx)).await?;
        if self.buf.is_empty() {
            return Ok(None);
        }
        let out = std::mem::take(&mut self.buf);
        self.consumed(out.len());
        Ok(Some(out))
    }

    /// Waits until `buf` has bytes or the channel is done.
    fn poll_fill(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.buf.is_empty() && !self.done {
            match ready!(self.rx.poll_recv(cx)) {
                Some(Chunk::Data(b)) => self.buf = b,
                Some(Chunk::Fin) => self.done = true,
                Some(Chunk::Error(e)) => {
                    self.done = true;
                    return Poll::Ready(Err(e.into()));
                }
                None => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "the connection to the node was lost",
                    )));
                }
            }
        }
        Poll::Ready(Ok(()))
    }
}

impl Drop for StreamReader {
    fn drop(&mut self) {
        // The sender of an abandoned channel must not wait for this reader forever.
        self.rx.close();
        let mut n = self.pending + u32::try_from(self.buf.len()).unwrap_or(0);
        while let Ok(c) = self.rx.try_recv() {
            if let Chunk::Data(b) = c {
                n += u32::try_from(b.len()).unwrap_or(0);
            }
        }
        if n > 0 {
            self.unacked.fetch_sub(n, Ordering::AcqRel);
            self.inner.grant(self.id, self.channel, n);
        }
    }
}

impl AsyncRead for StreamReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        ready!(self.poll_fill(cx))?;
        let n = self.buf.len().min(out.remaining());
        if n > 0 {
            out.put_slice(&self.buf[..n]);
            self.buf.advance(n);
            self.consumed(n);
        }
        Poll::Ready(Ok(()))
    }
}

/// Sends bytes on one channel, waiting while the peer's window is full.
#[derive(Debug)]
pub struct StreamWriter {
    inner: Arc<Inner>,
    id: u32,
    channel: u8,
    credit: Arc<Semaphore>,
}

impl StreamWriter {
    pub(super) fn new(inner: Arc<Inner>, id: u32, channel: u8, credit: Arc<Semaphore>) -> Self {
        Self {
            inner,
            id,
            channel,
            credit,
        }
    }

    fn broken() -> io::Error {
        io::Error::new(io::ErrorKind::BrokenPipe, "the stream is closed")
    }

    /// Bytes still go out in order when this is cancelled, but the last ones may be missing.
    pub async fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        for part in chunks(data) {
            let n = u32::try_from(part.len()).expect("small chunk");
            self.credit
                .acquire_many(n)
                .await
                .map_err(|_| Self::broken())?
                .forget();
            self.frame(Bytes::copy_from_slice(part), false).await?;
        }
        Ok(())
    }

    async fn frame(&self, payload: Bytes, fin: bool) -> io::Result<()> {
        let frame = DataFrame {
            stream_id: self.id,
            channel: self.channel,
            fin,
            payload,
        };
        if self.inner.send_data(&frame).await {
            Ok(())
        } else {
            Err(Self::broken())
        }
    }

    /// Tells the peer that nothing follows.
    pub async fn finish(self) -> io::Result<()> {
        self.frame(Bytes::new(), true).await
    }

    /// Sends everything `src` has; the number of bytes.
    pub async fn copy_from<R: AsyncRead + Unpin + ?Sized>(
        &mut self,
        src: &mut R,
    ) -> io::Result<u64> {
        let mut buf = vec![0; MAX_PAYLOAD_BYTES];
        let mut total = 0;
        loop {
            let n = src.read(&mut buf).await?;
            if n == 0 {
                return Ok(total);
            }
            self.write_all(&buf[..n]).await?;
            total += n as u64;
        }
    }

    /// As an [`tokio::io::AsyncWrite`]: what is written is sent by a task, and dropping (or
    /// shutting down) the writer ends the channel.
    pub fn into_async_write(mut self) -> tokio::io::DuplexStream {
        let (ours, mut theirs) = tokio::io::duplex(2 * MAX_PAYLOAD_BYTES);
        tokio::spawn(async move {
            if self.copy_from(&mut theirs).await.is_ok() {
                let _ = self.finish().await;
            }
        });
        ours
    }
}

/// Sends controls to a stream, from anywhere.
#[derive(Debug, Clone)]
pub struct StreamControls {
    inner: Arc<Inner>,
    id: u32,
}

impl StreamControls {
    pub fn send(&self, control: StreamControl) {
        self.inner.send_ctrl(&ControlMessage::StreamControl {
            stream_id: self.id,
            control,
        });
    }
}

/// A stream this side opened. Dropping it before it ended abandons it: the node kills the
/// process or removes the partial file.
#[derive(Debug)]
pub struct StreamHandle {
    pub info: StreamInfo,
    controls: StreamControls,
    stdin: Option<StreamWriter>,
    stdout: Option<StreamReader>,
    stderr: Option<StreamReader>,
    exit: oneshot::Receiver<Result<StreamExit, RemoteError>>,
}

impl StreamHandle {
    pub(super) fn new(
        inner: Arc<Inner>,
        id: u32,
        stdin: StreamWriter,
        stdout: StreamReader,
        stderr: StreamReader,
        exit: oneshot::Receiver<Result<StreamExit, RemoteError>>,
    ) -> Self {
        Self {
            info: StreamInfo::default(),
            controls: StreamControls { inner, id },
            stdin: Some(stdin),
            stdout: Some(stdout),
            stderr: Some(stderr),
            exit,
        }
    }

    pub fn controls(&self) -> StreamControls {
        self.controls.clone()
    }

    /// # Panics
    /// When called twice, like the other `take_*`.
    pub fn take_stdin(&mut self) -> StreamWriter {
        self.stdin.take().expect("stdin was taken")
    }

    pub fn take_stdout(&mut self) -> StreamReader {
        self.stdout.take().expect("stdout was taken")
    }

    pub fn take_stderr(&mut self) -> StreamReader {
        self.stderr.take().expect("stderr was taken")
    }

    /// How the stream ended. Everything the node sent before is already readable then.
    pub async fn wait(&mut self) -> Result<StreamExit, RemoteError> {
        (&mut self.exit).await.unwrap_or_else(|_| {
            Err(RemoteError::new(
                ErrorCode::Offline,
                "the connection to the node was lost",
            ))
        })
    }

    /// Sends exactly the bytes of `src` and waits for the node to accept them.
    pub async fn upload<R: AsyncRead + Unpin + ?Sized>(
        mut self,
        src: &mut R,
    ) -> io::Result<StreamExit> {
        let mut out = self.take_stdin();
        let sent = match out.copy_from(src).await {
            Ok(_) => out.finish().await,
            Err(e) => Err(e),
        };
        match sent {
            Ok(()) => {}
            // The node closed the stream early and says why.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
            Err(e) => return Err(e),
        }
        Ok(self.wait().await?)
    }

    /// The data channel as one reader that keeps the stream alive.
    pub fn into_reader(mut self) -> HeldReader {
        HeldReader {
            reader: self.take_stdout(),
            _stream: self,
        }
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        let StreamControls { inner, id } = &self.controls;
        if inner.remove_stream(*id) {
            inner.send_ctrl(&ControlMessage::StreamClose {
                stream_id: *id,
                exit: None,
                error: None,
            });
        }
    }
}

/// See [`StreamHandle::into_reader`].
#[derive(Debug)]
pub struct HeldReader {
    reader: StreamReader,
    _stream: StreamHandle,
}

impl AsyncRead for HeldReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.reader).poll_read(cx, out)
    }
}

/// A stream the server opened, on the node.
#[derive(Debug)]
pub struct IncomingStream {
    pub open: StreamOpen,
    /// Set when the server abandoned the stream or the connection is lost.
    pub cancelled: CancellationToken,
    pub controls: mpsc::UnboundedReceiver<StreamControl>,
    reader: Option<StreamReader>,
    writer: Option<StreamWriter>,
    stderr: Option<StreamWriter>,
    closer: Closer,
}

#[derive(Debug)]
struct Closer {
    inner: Arc<Inner>,
    id: u32,
}

impl IncomingStream {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        inner: Arc<Inner>,
        id: u32,
        open: StreamOpen,
        reader: StreamReader,
        writer: StreamWriter,
        stderr: StreamWriter,
        controls: mpsc::UnboundedReceiver<StreamControl>,
        cancelled: CancellationToken,
    ) -> Self {
        debug_assert_eq!(writer.channel, CHANNEL_DATA);
        Self {
            open,
            cancelled,
            controls,
            reader: Some(reader),
            writer: Some(writer),
            stderr: Some(stderr),
            closer: Closer { inner, id },
        }
    }

    /// # Panics
    /// When called twice, like the other `take_*`.
    pub fn take_reader(&mut self) -> StreamReader {
        self.reader.take().expect("the reader was taken")
    }

    pub fn take_writer(&mut self) -> StreamWriter {
        self.writer.take().expect("the writer was taken")
    }

    pub fn take_stderr(&mut self) -> StreamWriter {
        self.stderr.take().expect("stderr was taken")
    }

    /// Reports that the stream works, before any data.
    pub async fn opened(&self, info: StreamInfo) {
        let Closer { inner, id } = &self.closer;
        let stream_id = *id;
        inner
            .send_ordered(&ControlMessage::StreamOpened { stream_id, info })
            .await;
    }

    /// Ends the stream, after everything written to it.
    pub async fn finish(self, result: Result<StreamExit, RemoteError>) {
        let Closer { inner, id } = &self.closer;
        if inner.remove_stream(*id) {
            let (exit, error) = match result {
                Ok(e) => (Some(e), None),
                Err(e) => (None, Some(e)),
            };
            inner
                .send_ordered(&ControlMessage::StreamClose {
                    stream_id: *id,
                    exit,
                    error,
                })
                .await;
        }
    }
}

impl Drop for Closer {
    fn drop(&mut self) {
        if self.inner.remove_stream(self.id) {
            self.inner.send_ctrl(&ControlMessage::StreamClose {
                stream_id: self.id,
                exit: None,
                error: Some(RemoteError::failed("the node gave up on the stream")),
            });
        }
    }
}
