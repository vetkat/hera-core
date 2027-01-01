use hera_proto::frame::{frame_bounds, FrameError};
use hera_proto::message::Request;

/// The most bytes that can stand in front of the `{` of a frame: the digits of the size, with
/// room for zeros in front.
const MAX_PREFIX: usize = 32;

/// Why the bytes of a peer are not a list of requests.
#[derive(Debug, PartialEq, thiserror::Error)]
enum ReadError {
    /// The decoder refused the bytes.
    #[error("bad frame: {0}")]
    Frame(#[from] FrameError),
    /// The payload of a frame is not a request.
    #[error("the payload is not a request")]
    Json,
    /// More than [`MAX_PREFIX`] bytes arrived and no payload started.
    #[error("no size and no payload after 32 bytes")]
    NoFrame,
}

/// Turns the bytes of one connection into requests. It does no I/O.
#[derive(Debug, Default)]
struct FrameReader {
    /// The bytes that arrived and are not used yet.
    buf: Vec<u8>,
}

impl FrameReader {
    /// Adds bytes that arrived.
    fn extend(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Gives the next complete request, or `None` when the buffer holds no complete frame.
    ///
    /// After an error, do not use the reader again.
    fn next_request(&mut self) -> Result<Option<Request>, ReadError> {
        match frame_bounds(&self.buf)? {
            Some((start, end)) => {
                let request = self
                    .buf
                    .get(start..end)
                    .and_then(|payload| serde_json::from_slice(payload).ok());
                self.buf.drain(..end);
                request.map(Some).ok_or(ReadError::Json)
            }
            None => {
                // The decoder skips line ends in front of a frame, so they can go now. A peer
                // that sends only line ends then does not fill the buffer.
                let line_ends = self
                    .buf
                    .iter()
                    .take_while(|byte| matches!(byte, b'\n' | b'\r'))
                    .count();
                self.buf.drain(..line_ends);
                // A frame has its `{` within the first bytes. Without one, the decoder would
                // answer "not complete yet" for ever, for example to a peer that sends digits.
                let prefix = self.buf.get(..=MAX_PREFIX);
                if prefix.is_some_and(|prefix| !prefix.contains(&b'{')) {
                    return Err(ReadError::NoFrame);
                }
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use hera_proto::frame::{encode_frame, MAX_FRAME};
    use serde_json::{json, Value};

    fn request(action: &str, params: Vec<Value>) -> Request {
        Request {
            action: action.to_owned(),
            params,
        }
    }

    fn hello() -> Request {
        request("hello", vec![json!("token"), json!("ping")])
    }

    fn frame(request: &Request) -> Vec<u8> {
        encode_frame(&serde_json::to_string(request).unwrap())
    }

    /// Gives all requests that the reader holds now.
    fn drain(reader: &mut FrameReader) -> Result<Vec<Request>, ReadError> {
        let mut requests = Vec::new();
        while let Some(request) = reader.next_request()? {
            requests.push(request);
        }
        Ok(requests)
    }

    #[test]
    fn reader_gives_one_request_for_one_frame() {
        let mut reader = FrameReader::default();
        reader.extend(&frame(&hello()));
        assert_eq!(reader.next_request(), Ok(Some(hello())));
        assert_eq!(reader.next_request(), Ok(None));
    }

    #[test]
    fn reader_waits_for_the_last_byte() {
        let mut reader = FrameReader::default();
        let bytes = frame(&hello());
        let (last, front) = bytes.split_last().unwrap();
        for byte in front {
            reader.extend(&[*byte]);
            assert_eq!(reader.next_request(), Ok(None));
        }
        reader.extend(&[*last]);
        assert_eq!(reader.next_request(), Ok(Some(hello())));
    }

    #[test]
    fn reader_gives_two_requests_in_order() {
        let mut reader = FrameReader::default();
        let second = request("rooms", vec![]);
        let mut bytes = frame(&hello());
        bytes.extend(frame(&second));
        reader.extend(&bytes);
        assert_eq!(drain(&mut reader), Ok(vec![hello(), second]));
    }

    #[test]
    fn reader_skips_line_ends() {
        let mut reader = FrameReader::default();
        let second = request("rooms", vec![]);
        let mut bytes = b"\r\n".to_vec();
        bytes.extend(frame(&hello()));
        bytes.extend(b"\n\n");
        bytes.extend(frame(&second));
        bytes.extend(b"\n");
        reader.extend(&bytes);
        assert_eq!(drain(&mut reader), Ok(vec![hello(), second]));
    }

    #[test]
    fn reader_refuses_a_bad_frame() {
        let mut reader = FrameReader::default();
        reader.extend(b"x{}");
        assert_eq!(
            reader.next_request(),
            Err(ReadError::Frame(FrameError::Unexpected(b'x')))
        );

        let mut reader = FrameReader::default();
        reader.extend(b"1048577{");
        assert_eq!(
            reader.next_request(),
            Err(ReadError::Frame(FrameError::Oversize))
        );
    }

    #[test]
    fn reader_refuses_a_payload_that_is_not_a_request() {
        let mut reader = FrameReader::default();
        let mut bytes = frame(&hello());
        bytes.extend(encode_frame(r#"{"x":1}"#));
        reader.extend(&bytes);
        assert_eq!(reader.next_request(), Ok(Some(hello())));
        assert_eq!(reader.next_request(), Err(ReadError::Json));
    }

    #[test]
    fn reader_refuses_digits_without_a_payload() {
        let mut reader = FrameReader::default();
        reader.extend(&[b'1'; MAX_PREFIX]);
        assert_eq!(reader.next_request(), Ok(None));
        reader.extend(b"1");
        assert_eq!(reader.next_request(), Err(ReadError::NoFrame));
    }

    #[test]
    fn reader_takes_the_largest_frame_in_pieces() {
        // The payload is `{"do":"`, the action and `"}`: exactly MAX_FRAME bytes.
        let action = "a".repeat(MAX_FRAME - 9);
        let big = request(&action, vec![]);
        let payload = format!(r#"{{"do":"{action}"}}"#);
        assert_eq!(payload.len(), MAX_FRAME);
        let bytes = encode_frame(&payload);

        let mut reader = FrameReader::default();
        let mut requests = Vec::new();
        for piece in bytes.chunks(8192) {
            reader.extend(piece);
            requests.extend(drain(&mut reader).unwrap());
        }
        assert_eq!(requests, vec![big]);
    }

    #[test]
    fn reader_does_not_keep_line_ends() {
        let mut reader = FrameReader::default();
        let piece = [b'\n'; 8192];
        for _ in 0..256 {
            reader.extend(&piece);
            assert_eq!(reader.next_request(), Ok(None));
        }
        reader.extend(&frame(&hello()));
        assert_eq!(reader.next_request(), Ok(Some(hello())));
    }

    /// xorshift64: a small generator of pseudo-random numbers. The same start gives the same run.
    /// A copy of the one in the tests of `store.rs`.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn reader_gives_the_same_requests_for_random_pieces() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut sent = Vec::new();
        let mut bytes = Vec::new();
        for _ in 0..200 {
            let mut params = Vec::new();
            for _ in 0..next(&mut state) % 4 {
                let number = next(&mut state);
                params.push(if number % 2 == 0 {
                    json!(number % 1000)
                } else {
                    json!(format!("text {number} \n é"))
                });
            }
            let one = request(&format!("action{}", next(&mut state) % 10), params);
            if next(&mut state) % 5 == 0 {
                bytes.extend(b"\r\n");
            }
            bytes.extend(frame(&one));
            sent.push(one);
        }

        let mut reader = FrameReader::default();
        let mut got = Vec::new();
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            let size = (next(&mut state) % 64 + 1) as usize;
            let (piece, tail) = rest.split_at(size.min(rest.len()));
            reader.extend(piece);
            got.extend(drain(&mut reader).unwrap());
            rest = tail;
        }
        assert_eq!(got, sent);
    }
}
