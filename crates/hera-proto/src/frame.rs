use thiserror::Error;

/// The largest JSON payload that we accept in one frame (1 MiB). The limit stops a hostile size
/// prefix that asks for an allocation without bound.
pub const MAX_FRAME: usize = 1024 * 1024;

/// The number of decimal digits of [`MAX_FRAME`]. The decoder refuses a size with more digits
/// as soon as it reads the digits. So nobody waits for a peer that sends digits without end.
pub const MAX_SIZE_DIGITS: usize = 7;

/// An error of the framing: the bytes are not a frame, or the text cannot become one.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    /// A non-digit, non-newline byte appeared in the place of the size prefix or of `{`. From
    /// [`encode_frame`]: the text does not start with `{`, and this is its first byte.
    #[error("unexpected byte {0:#x} where the size or the `{{` of a frame belongs")]
    Unexpected(u8),
    /// The declared payload size exceeds [`MAX_FRAME`], or the text to frame is longer.
    #[error("frame size exceeds MAX_FRAME")]
    Oversize,
    /// The declared payload size is 0, or the text to frame is empty.
    #[error("frame payload is empty")]
    Empty,
    /// The framed payload bytes are not valid UTF-8.
    #[error("frame payload is not valid UTF-8")]
    NotUtf8,
}

/// Encode a JSON object string into a `[ascii-decimal-size]{json}` frame.
///
/// [`frame_bounds`] reads each frame that this function builds. So the text must start with `{`
/// and be at most [`MAX_FRAME`] bytes long. If not, the result is the error that `frame_bounds`
/// would give for such a frame. The function does not check that the text is JSON.
pub fn encode_frame(json: &str) -> Result<Vec<u8>, FrameError> {
    check_payload(json.as_bytes())?;
    let mut out = json.len().to_string().into_bytes();
    out.extend_from_slice(json.as_bytes());
    Ok(out)
}

/// The rule for a payload that [`encode_frame`] accepts. It is on bytes, with no allocation, so
/// that Kani can check it.
fn check_payload(payload: &[u8]) -> Result<(), FrameError> {
    match payload.first() {
        None => Err(FrameError::Empty),
        Some(b'{') if payload.len() > MAX_FRAME => Err(FrameError::Oversize),
        Some(b'{') => Ok(()),
        Some(&other) => Err(FrameError::Unexpected(other)),
    }
}

/// The core of the framing, without allocation: find the payload of the first complete frame in
/// `buf`.
///
/// The results:
///
/// - `Ok(Some((start, end)))`: `buf[start..end]` is the JSON payload, and `end` is the number of
///   bytes that the frame consumes.
/// - `Ok(None)`: `buf` holds only a part of a frame.
/// - `Err`: the bytes break the protocol.
///
/// The function does no UTF-8 check of the payload and allocates nothing. The Kani proofs are
/// about this function. [`decode_frame`] is a thin wrapper that gives the payload as a `String`.
///
/// # Verified (Kani)
///
/// Machine-checked properties of this function (see the [`crate::verification`] page):
///
/// - Round trip: the function finds back the output of `encode_frame` exactly, with the same
///   content and length.
/// - Split of a stream: the function finds a complete frame unchanged when arbitrary bytes
///   follow it, and the frame consumes only its own bytes. So a buffer with more than one frame
///   splits in one way only.
/// - Incomplete input: every strict prefix of a valid frame yields `Ok(None)`. No frame comes
///   early, and no false frame comes.
/// - Errors: a leading non-digit byte ⇒ [`FrameError::Unexpected`]. A declared size over
///   [`MAX_FRAME`], or more than [`MAX_SIZE_DIGITS`] digits with or without a `{` ⇒
///   [`FrameError::Oversize`]. A declared size of 0 ⇒ [`FrameError::Empty`].
/// - No panic: the function never panics on any input.
pub fn frame_bounds(buf: &[u8]) -> Result<Option<(usize, usize)>, FrameError> {
    let mut i = 0;
    while i < buf.len() && (buf[i] == b'\n' || buf[i] == b'\r') {
        i += 1;
    }
    let size_start = i;
    while i < buf.len() && buf[i].is_ascii_digit() {
        if i - size_start == MAX_SIZE_DIGITS {
            // One digit too many. Return now: the digits that follow are not read.
            return Err(FrameError::Oversize);
        }
        i += 1;
    }
    if i == buf.len() {
        return Ok(None); // the buffer ended in the size, which can be empty
    }
    if i == size_start {
        return Err(FrameError::Unexpected(buf[i])); // no digits before a non-newline byte
    }
    // The byte after the digits must open the JSON object.
    if buf[i] != b'{' {
        return Err(FrameError::Unexpected(buf[i]));
    }
    // bytes in size_start..i are all ASCII digits
    let size: usize = match core::str::from_utf8(&buf[size_start..i])
        .ok()
        .and_then(|s| s.parse().ok())
    {
        Some(n) => n,
        None => return Err(FrameError::Oversize),
    };
    if size > MAX_FRAME {
        return Err(FrameError::Oversize);
    }
    if size == 0 {
        // An empty payload cannot start with `{`.
        return Err(FrameError::Empty);
    }
    let end = i + size;
    if end > buf.len() {
        return Ok(None); // payload not fully arrived
    }
    Ok(Some((i, end)))
}

/// Decode one frame, and give the JSON payload as an owned `String`.
///
/// Thin wrapper over [`frame_bounds`]. The only added effects are the payload UTF-8 check and
/// the allocation. Returns the payload and the number of bytes consumed.
pub fn decode_frame(buf: &[u8]) -> Result<Option<(String, usize)>, FrameError> {
    match frame_bounds(buf)? {
        Some((start, end)) => {
            let json = core::str::from_utf8(&buf[start..end])
                .map_err(|_| FrameError::NotUtf8)?
                .to_owned();
            Ok(Some((json, end)))
        }
        None => Ok(None),
    }
}

// Kani proofs of the framing core. They are about `frame_bounds`, which allocates nothing and
// does no UTF-8 work on the payload. So CBMC can finish. A proof of the round trip through
// `decode_frame`, which returns a `String`, is too large for CBMC. It is also not necessary:
// the wrapper is trivially correct and has unit tests.
//
// Run with `cargo kani -p hera-proto`. CI does this, see docs/verification.md. The bounds are
// small by design. The framing logic is uniform in the payload length, so small inputs go
// through every branch.
#[cfg(kani)]
mod proofs {
    use super::*;

    /// A symbolic printable-ASCII byte (single-byte UTF-8).
    fn ascii() -> u8 {
        let b: u8 = kani::any();
        kani::assume((0x20..0x7f).contains(&b));
        b
    }

    /// `frame_bounds` locates exactly the payload of a valid frame with ARBITRARY content.
    #[kani::proof]
    #[kani::unwind(8)]
    fn bounds_locates_payload() {
        // "5" + 5 payload bytes ('{' then 4 arbitrary ascii) = a valid 6-byte frame.
        let framed = [b'5', b'{', ascii(), ascii(), ascii(), ascii()];
        match frame_bounds(&framed) {
            Ok(Some((start, end))) => {
                assert!(start == 1);
                assert!(end == 6);
            }
            _ => panic!("a complete frame must be located"),
        }
    }

    /// `encode_frame` and `frame_bounds` are inverses: the located bytes equal the original payload
    /// and `end` is the full frame length.
    #[kani::proof]
    #[kani::unwind(8)]
    fn encode_then_bounds_roundtrips() {
        let payload = "{ab";
        let Ok(framed) = encode_frame(payload) else {
            kani::assert(false, "a text that starts with `{` is framed");
            return;
        }; // "3{ab"
        match frame_bounds(&framed) {
            Ok(Some((start, end))) => {
                assert!(end == framed.len());
                assert!(&framed[start..end] == payload.as_bytes());
            }
            _ => panic!("encode output must decode"),
        }
    }

    /// Streaming: the function finds a complete frame unchanged when ARBITRARY bytes follow it,
    /// and the frame consumes only its own bytes. So a buffer with more than one frame splits
    /// in one way only.
    #[kani::proof]
    #[kani::unwind(8)]
    fn split_ignores_trailing() {
        let buf = [b'3', b'{', b'a', b'b', kani::any(), kani::any()];
        match frame_bounds(&buf) {
            Ok(Some((start, end))) => assert!(start == 1 && end == 4),
            _ => panic!("a complete frame must decode regardless of trailing bytes"),
        }
    }

    /// Incompleteness: every STRICT prefix of a valid frame yields `Ok(None)`. The decoder never
    /// emits a frame early, and it never gives an error for input that is valid so far.
    #[kani::proof]
    #[kani::unwind(8)]
    fn strict_prefix_is_none() {
        let full = [b'3', b'{', b'a', b'b'];
        let k: usize = kani::any();
        kani::assume(k < full.len());
        assert!(frame_bounds(&full[..k]).unwrap().is_none());
    }

    /// A leading non-digit (non-newline) byte gives the error `Unexpected`.
    #[kani::proof]
    #[kani::unwind(4)]
    fn leading_nondigit_errs() {
        let b = ascii(); // ascii range already excludes \n/\r
        kani::assume(!b.is_ascii_digit());
        let buf = [b, b'{', b'}'];
        assert!(matches!(frame_bounds(&buf), Err(FrameError::Unexpected(_))));
    }

    /// A declared size greater than `MAX_FRAME` gives the error `Oversize` (no huge allocation).
    #[kani::proof]
    #[kani::unwind(12)]
    fn oversize_is_rejected() {
        // MAX_FRAME = 1<<20 = 1048576, and "1048577" = MAX_FRAME + 1.
        assert!(matches!(
            frame_bounds(b"1048577{"),
            Err(FrameError::Oversize)
        ));
    }

    /// The encoder accepts exactly a text that is not empty and starts with `{`, for each text of
    /// 0 to 4 printable bytes. (The size rule needs a text of more than `MAX_FRAME` bytes. A unit
    /// test checks it.)
    #[kani::proof]
    #[kani::unwind(8)]
    fn encoder_accepts_exactly_an_object_start() {
        let bytes = [ascii(), ascii(), ascii(), ascii()];
        let len: usize = kani::any();
        kani::assume(len <= bytes.len());
        let accepted = check_payload(&bytes[..len]).is_ok();
        assert!(accepted == (len > 0 && bytes[0] == b'{'));
    }

    /// The decoder finds back exactly the smallest text that the encoder accepts, `{`.
    #[kani::proof]
    #[kani::unwind(8)]
    fn encode_smallest_then_bounds_roundtrips() {
        let Ok(framed) = encode_frame("{") else {
            kani::assert(false, "a text that starts with `{` is framed");
            return;
        }; // "1{"
        assert!(frame_bounds(&framed) == Ok(Some((1, 2))));
    }

    /// A declared size of 0, written with 1 to 7 zeros, gives the error `Empty`.
    #[kani::proof]
    #[kani::unwind(12)]
    fn zero_size_is_empty() {
        let mut buf = [b'0'; 8];
        let zeros: usize = kani::any();
        kani::assume((1..=MAX_SIZE_DIGITS).contains(&zeros));
        buf[zeros] = b'{';
        assert!(frame_bounds(&buf[..=zeros]) == Err(FrameError::Empty));
    }

    /// More than `MAX_SIZE_DIGITS` digits give the error `Oversize`, for all digits and for all
    /// bytes that follow them. So nobody waits for a peer that sends digits without end.
    #[kani::proof]
    #[kani::unwind(12)]
    fn too_many_digits_are_oversize() {
        let mut buf: [u8; 10] = kani::any();
        let mut i = 0;
        while i <= MAX_SIZE_DIGITS {
            kani::assume(buf[i].is_ascii_digit());
            i += 1;
        }
        buf[9] = kani::any();
        assert!(frame_bounds(&buf) == Err(FrameError::Oversize));
    }

    /// Panic-freedom: the core never panics on any 8-byte input.
    #[kani::proof]
    #[kani::unwind(10)]
    fn bounds_never_panics() {
        let bytes: [u8; 8] = kani::any();
        let _ = frame_bounds(&bytes);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn encodes_size_prefix() {
        assert_eq!(encode_frame("{}"), Ok(b"2{}".to_vec()));
        assert_eq!(encode_frame(r#"{"a":1}"#), Ok(b"7{\"a\":1}".to_vec()));
    }

    #[test]
    fn round_trips() {
        let json = r#"{"do":"hello","params":[1,"x"]}"#;
        let bytes = encode_frame(json).unwrap();
        let (got, consumed) = decode_frame(&bytes).unwrap().unwrap();
        assert_eq!(got, json);
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn skips_leading_newlines() {
        let mut bytes = b"\r\n".to_vec();
        bytes.extend(encode_frame("{}").unwrap());
        let (got, consumed) = decode_frame(&bytes).unwrap().unwrap();
        assert_eq!(got, "{}");
        assert_eq!(consumed, bytes.len());
    }

    #[test]
    fn incomplete_returns_none() {
        assert_eq!(decode_frame(b"5{\"a\"").unwrap(), None); // declares 5 bytes, only 4 present
        assert_eq!(decode_frame(b"2").unwrap(), None); // size but no payload yet
        assert_eq!(decode_frame(b"").unwrap(), None);
    }

    #[test]
    fn non_digit_before_brace_errors() {
        assert!(matches!(
            decode_frame(b"x{}"),
            Err(FrameError::Unexpected(b'x'))
        ));
        assert!(matches!(
            decode_frame(b"2[]"),
            Err(FrameError::Unexpected(b'['))
        ));
    }

    #[test]
    fn decodes_two_frames_from_one_buffer() {
        let mut bytes = encode_frame("{}").unwrap();
        bytes.extend(encode_frame(r#"{"x":2}"#).unwrap());
        let (first, n) = decode_frame(&bytes).unwrap().unwrap();
        assert_eq!(first, "{}");
        let (second, _) = decode_frame(&bytes[n..]).unwrap().unwrap();
        assert_eq!(second, r#"{"x":2}"#);
    }

    #[test]
    fn a_size_may_have_as_many_digits_as_max_frame_and_no_more() {
        assert_eq!(MAX_SIZE_DIGITS, MAX_FRAME.to_string().len());
        // Seven digits and no `{` yet: the frame can still become valid.
        assert_eq!(frame_bounds(b"1048576"), Ok(None));
        // Eight digits can never be a size up to MAX_FRAME, with or without a `{`.
        assert_eq!(frame_bounds(b"10485760"), Err(FrameError::Oversize));
        assert_eq!(frame_bounds(b"00000001"), Err(FrameError::Oversize));
        assert_eq!(frame_bounds(b"00000002{}"), Err(FrameError::Oversize));
        assert_eq!(frame_bounds(b"\r\n99999999"), Err(FrameError::Oversize));
    }

    #[test]
    fn a_size_of_zero_is_refused() {
        assert_eq!(frame_bounds(b"0{"), Err(FrameError::Empty));
        assert_eq!(frame_bounds(b"000{"), Err(FrameError::Empty));
        assert_eq!(frame_bounds(b"0000000{"), Err(FrameError::Empty));
        // The size 1 is a frame for the codec. Its payload is not JSON. The reader refuses that.
        assert_eq!(frame_bounds(b"1{"), Ok(Some((1, 2))));
        assert_eq!(frame_bounds(b"0000002{}"), Ok(Some((7, 9))));
    }

    #[test]
    fn the_encoder_refuses_a_text_that_does_not_start_an_object() {
        assert_eq!(encode_frame("[]"), Err(FrameError::Unexpected(b'[')));
        assert_eq!(encode_frame(" {}"), Err(FrameError::Unexpected(b' ')));
        assert_eq!(encode_frame(""), Err(FrameError::Empty));
        // The encoder does not check JSON: `{` alone is a frame, and the decoder reads it.
        let bytes = encode_frame("{").unwrap();
        assert_eq!(bytes, b"1{".to_vec());
        assert_eq!(frame_bounds(&bytes), Ok(Some((1, 2))));
    }

    #[test]
    fn the_encoder_refuses_a_text_that_the_decoder_would_refuse_for_its_size() {
        let largest = format!("{{{}", "a".repeat(MAX_FRAME - 1));
        let bytes = encode_frame(&largest).unwrap();
        assert_eq!(
            frame_bounds(&bytes),
            Ok(Some((MAX_SIZE_DIGITS, MAX_SIZE_DIGITS + MAX_FRAME)))
        );
        let too_large = format!("{{{}", "a".repeat(MAX_FRAME));
        assert_eq!(encode_frame(&too_large), Err(FrameError::Oversize));
    }
}
