use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use bytes::Bytes;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::stream::{Chunk, IncomingStream, StreamHandle, StreamReader, StreamWriter};
use crate::{
    CHANNEL_DATA, CHANNEL_STDERR, ControlMessage, DataFrame, ErrorCode, FrameError, GoodbyeReason,
    Incoming, MAX_PAYLOAD_BYTES, RemoteError, RpcCall, STREAM_WINDOW, StreamControl, StreamExit,
    StreamInfo, StreamOpen,
};

/// Data frames queued for the socket. Few, so that a control message never waits long.
const DATA_QUEUE: usize = 16;

/// One message of the transport (a WebSocket on both ends).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireFrame {
    Text(String),
    Binary(Bytes),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Opens streams and calls RPCs.
    Server,
    /// Serves them.
    Node,
}

/// The peer broke the protocol: the connection must be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProtocolError {
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error("stream {0} exceeded its flow-control window")]
    WindowExceeded(u32),
}

/// Something the owner of the connection has to act on.
#[derive(Debug)]
pub enum Event {
    /// Node only: answer with [`IncomingRpc::respond`].
    Rpc(IncomingRpc),
    /// Node only.
    Stream(IncomingStream),
    Goodbye(GoodbyeReason),
    /// The answer to the ping with this nonce.
    Pong(u64),
}

/// Receiving half of one channel of a stream.
pub(super) struct ChannelIn {
    tx: mpsc::UnboundedSender<Chunk>,
    /// Received and not yet granted back.
    unacked: Arc<AtomicU32>,
}

pub(super) struct Slot {
    channels: [Option<ChannelIn>; 2],
    credit: [Arc<Semaphore>; 2],
    opened: Option<oneshot::Sender<Result<StreamInfo, RemoteError>>>,
    exit: Option<oneshot::Sender<Result<StreamExit, RemoteError>>>,
    controls: Option<mpsc::UnboundedSender<StreamControl>>,
    cancelled: CancellationToken,
}

impl Drop for Slot {
    fn drop(&mut self) {
        for c in &self.credit {
            c.close();
        }
        self.cancelled.cancel();
    }
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, RemoteError>>>;

#[derive(Default)]
struct State {
    streams: HashMap<u32, Slot>,
    /// Server: calls waiting for their answer.
    calls: Pending,
    /// Node: requests being served.
    serving: HashMap<u64, CancellationToken>,
}

pub(super) struct Inner {
    role: Role,
    /// Never blocks: small messages that must overtake queued data.
    ctrl: mpsc::UnboundedSender<WireFrame>,
    /// Stream bytes, and the messages that must keep their place among them.
    data: mpsc::Sender<WireFrame>,
    state: Mutex<State>,
    next_id: AtomicU64,
    closed: CancellationToken,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mux").field("role", &self.role).finish()
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("mux state")
    }

    pub(super) fn send_ctrl(&self, m: &ControlMessage) {
        let _ = self.ctrl.send(WireFrame::Text(m.encode()));
    }

    /// Queued behind every data frame sent before it.
    pub(super) async fn send_ordered(&self, m: &ControlMessage) {
        let _ = self.data.send(WireFrame::Text(m.encode())).await;
    }

    pub(super) async fn send_data(&self, f: &DataFrame) -> bool {
        self.data.send(WireFrame::Binary(f.encode())).await.is_ok()
    }

    /// Forgets a stream; whether it was still there.
    pub(super) fn remove_stream(&self, id: u32) -> bool {
        let slot = self.state().streams.remove(&id);
        slot.is_some()
    }

    pub(super) fn grant(&self, stream_id: u32, channel: u8, bytes: u32) {
        self.send_ctrl(&ControlMessage::StreamWindow {
            stream_id,
            channel,
            bytes,
        });
    }
}

fn offline() -> RemoteError {
    RemoteError::new(ErrorCode::Offline, "the connection to the node was lost")
}

/// One connection. Feed it what arrives ([`Mux::receive`]) and send what its [`Outbox`] yields.
#[derive(Debug, Clone)]
pub struct Mux {
    inner: Arc<Inner>,
}

/// What has to go out, most urgent first.
pub struct Outbox {
    ctrl: mpsc::UnboundedReceiver<WireFrame>,
    data: mpsc::Receiver<WireFrame>,
    closed: CancellationToken,
}

impl Outbox {
    /// `None` once the connection was closed with [`Mux::close`] and control messages are sent.
    pub async fn next(&mut self) -> Option<WireFrame> {
        tokio::select! {
            biased;
            m = self.ctrl.recv() => m,
            () = self.closed.cancelled() => None,
            m = self.data.recv() => m,
        }
    }
}

impl Mux {
    pub fn new(role: Role) -> (Self, Outbox) {
        let (ctrl, ctrl_rx) = mpsc::unbounded_channel();
        let (data, data_rx) = mpsc::channel(DATA_QUEUE);
        let closed = CancellationToken::new();
        let inner = Arc::new(Inner {
            role,
            ctrl,
            data,
            state: Mutex::default(),
            next_id: AtomicU64::new(1),
            closed: closed.clone(),
        });
        let outbox = Outbox {
            ctrl: ctrl_rx,
            data: data_rx,
            closed,
        };
        (Self { inner }, outbox)
    }

    /// Ends every call and stream with an error. The owner drops the socket afterwards.
    pub fn close(&self) {
        self.inner.closed.cancel();
        let state = std::mem::take(&mut *self.inner.state());
        for c in state.serving.values() {
            c.cancel();
        }
    }

    pub fn is_closed(&self) -> bool {
        self.inner.closed.is_cancelled()
    }

    /// Resolves when the connection is over.
    pub async fn closed(&self) {
        self.inner.closed.cancelled().await;
    }

    pub fn send(&self, m: &ControlMessage) {
        self.inner.send_ctrl(m);
    }

    /// Calls an RPC and decodes its result. Dropping the future cancels the request.
    pub async fn call<T: DeserializeOwned>(&self, call: RpcCall) -> Result<T, RemoteError> {
        struct Cancel<'a>(&'a Inner, u64);
        impl Drop for Cancel<'_> {
            fn drop(&mut self) {
                if self.0.state().calls.remove(&self.1).is_some() {
                    self.0.send_ctrl(&ControlMessage::RpcCancel { id: self.1 });
                }
            }
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.inner.state().calls.insert(id, tx);
        // After the insert: `close` either saw the entry or is seen here.
        if self.is_closed() {
            self.inner.state().calls.remove(&id);
            return Err(offline());
        }
        let _guard = Cancel(&self.inner, id);
        self.send(&ControlMessage::RpcRequest { id, call });
        let value = rx.await.map_err(|_| offline())??;
        serde_json::from_value(value)
            .map_err(|e| RemoteError::failed(format!("unexpected answer from the node: {e}")))
    }

    /// Opens a stream and waits until the node has the file open or the process running.
    pub async fn open(&self, open: StreamOpen) -> Result<StreamHandle, RemoteError> {
        let id = loop {
            let n = self.inner.next_id.fetch_add(1, Ordering::Relaxed) as u32;
            if n != 0 && !self.inner.state().streams.contains_key(&n) {
                break n;
            }
        };
        let (opened_tx, opened_rx) = oneshot::channel();
        let (exit_tx, exit_rx) = oneshot::channel();
        let (mut slot, stdout, stderr, stdin) = self.slot(id);
        slot.opened = Some(opened_tx);
        slot.exit = Some(exit_tx);
        self.inner.state().streams.insert(id, slot);
        if self.is_closed() {
            self.inner.remove_stream(id);
            return Err(offline());
        }
        let mut handle = StreamHandle::new(self.inner.clone(), id, stdin, stdout, stderr, exit_rx);
        self.send(&ControlMessage::StreamOpen {
            stream_id: id,
            open,
        });
        handle.info = opened_rx.await.map_err(|_| offline())??;
        Ok(handle)
    }

    /// The bookkeeping of stream `id` with its readers (data, stderr) and its data writer.
    fn slot(&self, id: u32) -> (Slot, StreamReader, StreamReader, StreamWriter) {
        let credit = [(); 2].map(|()| Arc::new(Semaphore::new(STREAM_WINDOW as usize)));
        let (data, data_rx) = self.channel(id, CHANNEL_DATA);
        let (err, err_rx) = self.channel(id, CHANNEL_STDERR);
        let writer = StreamWriter::new(self.inner.clone(), id, CHANNEL_DATA, credit[0].clone());
        (
            Slot {
                channels: [Some(data), Some(err)],
                credit,
                opened: None,
                exit: None,
                controls: None,
                cancelled: CancellationToken::new(),
            },
            data_rx,
            err_rx,
            writer,
        )
    }

    fn channel(&self, id: u32, channel: u8) -> (ChannelIn, StreamReader) {
        let (tx, rx) = mpsc::unbounded_channel();
        let unacked = Arc::new(AtomicU32::new(0));
        let reader = StreamReader::new(self.inner.clone(), id, channel, rx, unacked.clone());
        (ChannelIn { tx, unacked }, reader)
    }

    /// Handles one received message.
    pub fn receive(&self, frame: WireFrame) -> Result<Option<Event>, ProtocolError> {
        match frame {
            WireFrame::Binary(raw) => self.data(DataFrame::decode(raw)?).map(|()| None),
            WireFrame::Text(text) => Ok(self.control(ControlMessage::decode(&text))),
        }
    }

    fn data(&self, f: DataFrame) -> Result<(), ProtocolError> {
        let mut state = self.inner.state();
        // A late frame of a stream this side gave up.
        let Some(slot) = state.streams.get_mut(&f.stream_id) else {
            return Ok(());
        };
        let Some(ch) = &slot.channels[usize::from(f.channel)] else {
            return Ok(());
        };
        let len = u32::try_from(f.payload.len()).unwrap_or(u32::MAX);
        if len > 0 {
            let before = ch.unacked.fetch_add(len, Ordering::AcqRel);
            if before.saturating_add(len) > STREAM_WINDOW {
                return Err(ProtocolError::WindowExceeded(f.stream_id));
            }
            if ch.tx.send(Chunk::Data(f.payload)).is_err() {
                // Nobody reads this channel: let the sender go on.
                ch.unacked.fetch_sub(len, Ordering::AcqRel);
                self.inner.grant(f.stream_id, f.channel, len);
            }
        }
        if f.fin {
            let _ = ch.tx.send(Chunk::Fin);
            slot.channels[usize::from(f.channel)] = None;
        }
        Ok(())
    }

    fn control(&self, m: Incoming) -> Option<Event> {
        let m = match m {
            Incoming::Known(m) => *m,
            Incoming::UnknownRpc(id) => {
                self.refuse_rpc(id);
                return None;
            }
            Incoming::UnknownStream(id) => {
                self.refuse_stream(id);
                return None;
            }
            Incoming::Unknown => return None,
        };
        match m {
            ControlMessage::Ping { nonce } => self.send(&ControlMessage::Pong { nonce }),
            ControlMessage::Pong { nonce } => return Some(Event::Pong(nonce)),
            ControlMessage::Goodbye { reason } => return Some(Event::Goodbye(reason)),
            ControlMessage::RpcRequest { id, .. } if self.inner.role == Role::Server => {
                self.refuse_rpc(id);
            }
            ControlMessage::RpcRequest { id, call } => {
                let cancelled = CancellationToken::new();
                self.inner.state().serving.insert(id, cancelled.clone());
                return Some(Event::Rpc(IncomingRpc {
                    call: Some(call),
                    cancelled,
                    id,
                    inner: self.inner.clone(),
                    answered: false,
                }));
            }
            ControlMessage::RpcCancel { id } => {
                if let Some(c) = self.inner.state().serving.remove(&id) {
                    c.cancel();
                }
            }
            ControlMessage::RpcResponse { id, result, error } => {
                if let Some(tx) = self.inner.state().calls.remove(&id) {
                    let _ = tx.send(match error {
                        Some(e) => Err(e),
                        None => Ok(result.unwrap_or(Value::Null)),
                    });
                }
            }
            ControlMessage::StreamOpen { stream_id, .. } if self.inner.role == Role::Server => {
                self.refuse_stream(stream_id);
            }
            ControlMessage::StreamOpen { stream_id, open } => {
                return Some(Event::Stream(self.accept(stream_id, open)));
            }
            ControlMessage::StreamOpened { stream_id, info } => {
                if let Some(s) = self.inner.state().streams.get_mut(&stream_id)
                    && let Some(tx) = s.opened.take()
                {
                    let _ = tx.send(Ok(info));
                }
            }
            ControlMessage::StreamControl { stream_id, control } => {
                if let Some(s) = self.inner.state().streams.get(&stream_id)
                    && let Some(tx) = &s.controls
                {
                    let _ = tx.send(control);
                }
            }
            ControlMessage::StreamWindow {
                stream_id,
                channel,
                bytes,
            } => {
                if let Some(s) = self.inner.state().streams.get(&stream_id)
                    && let Some(credit) = s.credit.get(usize::from(channel))
                {
                    // More than a full window was never owed.
                    let room = (STREAM_WINDOW as usize).saturating_sub(credit.available_permits());
                    credit.add_permits(room.min(bytes as usize));
                }
            }
            ControlMessage::StreamClose {
                stream_id,
                exit,
                error,
            } => self.stream_closed(stream_id, exit, error),
            // Only meaningful before the mux takes over.
            ControlMessage::Hello(_)
            | ControlMessage::HelloAck(_)
            | ControlMessage::HelloReject(_) => {}
        }
        None
    }

    fn refuse_rpc(&self, id: u64) {
        self.send(&ControlMessage::RpcResponse {
            id,
            result: None,
            error: Some(unsupported()),
        });
    }

    fn refuse_stream(&self, stream_id: u32) {
        self.send(&ControlMessage::StreamClose {
            stream_id,
            exit: None,
            error: Some(unsupported()),
        });
    }

    fn accept(&self, id: u32, open: StreamOpen) -> IncomingStream {
        let (mut slot, reader, _, writer) = self.slot(id);
        let (controls, controls_rx) = mpsc::unbounded_channel();
        let cancelled = slot.cancelled.clone();
        let stderr = StreamWriter::new(
            self.inner.clone(),
            id,
            CHANNEL_STDERR,
            slot.credit[1].clone(),
        );
        slot.controls = Some(controls);
        self.inner.state().streams.insert(id, slot);
        IncomingStream::new(
            self.inner.clone(),
            id,
            open,
            reader,
            writer,
            stderr,
            controls_rx,
            cancelled,
        )
    }

    fn stream_closed(&self, id: u32, exit: Option<StreamExit>, error: Option<RemoteError>) {
        let Some(mut slot) = self.inner.state().streams.remove(&id) else {
            return;
        };
        if self.inner.role == Role::Node {
            return; // Abandoned: dropping the slot cancels its work.
        }
        for ch in slot.channels.iter().flatten() {
            let _ = ch.tx.send(match &error {
                Some(e) => Chunk::Error(e.clone()),
                None => Chunk::Fin,
            });
        }
        let result = match error {
            Some(e) => Err(e),
            None => Ok(exit.unwrap_or_default()),
        };
        if let Some(tx) = slot.opened.take() {
            let _ = tx.send(match &result {
                Err(e) => Err(e.clone()),
                Ok(_) => Ok(StreamInfo::default()),
            });
        }
        if let Some(tx) = slot.exit.take() {
            let _ = tx.send(result);
        }
    }
}

fn unsupported() -> RemoteError {
    RemoteError::new(
        ErrorCode::Unsupported,
        "not supported by this version of oort-node; update it",
    )
}

/// A request to answer. Dropping it unanswered reports a failure.
#[derive(Debug)]
pub struct IncomingRpc {
    call: Option<RpcCall>,
    /// Set when nobody waits for the answer any more.
    pub cancelled: CancellationToken,
    id: u64,
    inner: Arc<Inner>,
    answered: bool,
}

impl IncomingRpc {
    /// # Panics
    /// When called twice.
    pub fn take_call(&mut self) -> RpcCall {
        self.call.take().expect("the call was taken")
    }

    pub fn respond<T: Serialize>(mut self, result: Result<T, RemoteError>) {
        let result = result
            .and_then(|v| serde_json::to_value(v).map_err(|e| RemoteError::failed(e.to_string())));
        self.answer(result);
    }

    fn answer(&mut self, result: Result<Value, RemoteError>) {
        self.answered = true;
        if self.inner.state().serving.remove(&self.id).is_none() {
            return;
        }
        let (result, error) = match result {
            Ok(v) => (Some(v), None),
            Err(e) => (None, Some(e)),
        };
        self.inner.send_ctrl(&ControlMessage::RpcResponse {
            id: self.id,
            result,
            error,
        });
    }
}

impl Drop for IncomingRpc {
    fn drop(&mut self) {
        if !self.answered {
            self.answer(Err(RemoteError::failed("the node gave up on the request")));
        }
    }
}

/// Payloads are split so that streams take turns.
pub(super) fn chunks(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.chunks(MAX_PAYLOAD_BYTES)
}
