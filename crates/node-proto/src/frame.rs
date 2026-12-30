use bytes::{BufMut, Bytes, BytesMut};

/// `[stream_id: u32 BE][flags: u8][reserved: 3 bytes]`, then the payload.
pub const FRAME_HEADER_BYTES: usize = 8;

/// The main channel: stdin, stdout, PTY bytes, file contents.
pub const CHANNEL_DATA: u8 = 0;
/// Stderr of a process that is not on a PTY.
pub const CHANNEL_STDERR: u8 = 1;

const FLAG_FIN: u8 = 0b0000_0001;
const FLAG_STDERR: u8 = 0b0000_0010;

/// One binary WebSocket message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataFrame {
    pub stream_id: u32,
    /// [`CHANNEL_DATA`] or [`CHANNEL_STDERR`].
    pub channel: u8,
    /// No more bytes follow on this channel in this direction.
    pub fin: bool,
    pub payload: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("binary frame of {0} bytes is shorter than its header")]
    TooShort(usize),
}

impl DataFrame {
    pub fn encode(&self) -> Bytes {
        let mut out = BytesMut::with_capacity(FRAME_HEADER_BYTES + self.payload.len());
        out.put_u32(self.stream_id);
        let mut flags = 0;
        if self.fin {
            flags |= FLAG_FIN;
        }
        if self.channel == CHANNEL_STDERR {
            flags |= FLAG_STDERR;
        }
        out.put_u8(flags);
        out.put_bytes(0, 3);
        out.put_slice(&self.payload);
        out.freeze()
    }

    /// Unknown flags and reserved bytes are ignored, so that they can get a meaning later.
    pub fn decode(raw: Bytes) -> Result<Self, FrameError> {
        if raw.len() < FRAME_HEADER_BYTES {
            return Err(FrameError::TooShort(raw.len()));
        }
        let flags = raw[4];
        Ok(Self {
            stream_id: u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]),
            channel: if flags & FLAG_STDERR != 0 {
                CHANNEL_STDERR
            } else {
                CHANNEL_DATA
            },
            fin: flags & FLAG_FIN != 0,
            payload: raw.slice(FRAME_HEADER_BYTES..),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_fixed() {
        let f = DataFrame {
            stream_id: 0x0102_0304,
            channel: CHANNEL_STDERR,
            fin: true,
            payload: Bytes::from_static(b"\x00hi"),
        };
        let raw = f.encode();
        assert_eq!(&raw[..], b"\x01\x02\x03\x04\x03\x00\x00\x00\x00hi");
        assert_eq!(DataFrame::decode(raw).unwrap(), f);
    }

    #[test]
    fn empty_payload_and_short_frames() {
        let f = DataFrame {
            stream_id: 7,
            channel: CHANNEL_DATA,
            fin: false,
            payload: Bytes::new(),
        };
        assert_eq!(DataFrame::decode(f.encode()).unwrap(), f);
        assert_eq!(
            DataFrame::decode(Bytes::from_static(b"\0\0\0\x01\0\0\0")),
            Err(FrameError::TooShort(7))
        );
    }

    #[test]
    fn future_flags_are_ignored() {
        let f = DataFrame::decode(Bytes::from_static(b"\0\0\0\x01\xf0\x09\x09\x09x")).unwrap();
        assert_eq!((f.channel, f.fin), (CHANNEL_DATA, false));
        assert_eq!(&f.payload[..], b"x");
    }
}
