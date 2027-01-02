//! A scripted core for the tests: the other end of a stream in memory. The test decides each
//! byte that it sends.

use hera_proto::frame::frame_bounds;
use hera_proto::message::{encode_event, encode_response, Event, Request, Response};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};

/// The token of the tests.
pub(crate) const TOKEN: &str = "a-token-of-the-tests-0123456789abcdef";

/// Runs `future` with a time limit on the paused clock, so a wait that never ends fails.
pub(crate) async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("the test waited for something that did not happen")
}

/// The core side of a connection in memory.
pub(crate) struct Core {
    stream: DuplexStream,
    buf: Vec<u8>,
}

/// A connection in memory: the side of the plugin, and the scripted core.
pub(crate) fn pair() -> (DuplexStream, Core) {
    let (plugin, core) = tokio::io::duplex(64 * 1024);
    (
        plugin,
        Core {
            stream: core,
            buf: Vec::new(),
        },
    )
}

impl Core {
    /// The next request of the plugin. `None`: the plugin closed the connection.
    pub(crate) async fn request(&mut self) -> Option<Request> {
        loop {
            if let Some((start, end)) = frame_bounds(&self.buf).unwrap() {
                let request = serde_json::from_slice(&self.buf[start..end]).unwrap();
                self.buf.drain(..end);
                return Some(request);
            }
            let mut chunk = [0u8; 4096];
            let count = self.stream.read(&mut chunk).await.unwrap();
            if count == 0 {
                return None;
            }
            self.buf.extend_from_slice(&chunk[..count]);
        }
    }

    /// Sends bytes as they are.
    pub(crate) async fn bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).await.unwrap();
    }

    /// Sends a response.
    pub(crate) async fn respond(&mut self, response: Response) {
        self.bytes(&encode_response(&response).unwrap()).await;
    }

    /// Sends an event with the name `name` and the parameters `params`.
    pub(crate) async fn event(&mut self, name: &str, params: serde_json::Value) {
        let event = Event {
            event: name.into(),
            params: params.as_array().unwrap().clone(),
        };
        self.bytes(&encode_event(&event).unwrap()).await;
    }

    /// Reads one request, checks its name, and answers `ok`.
    pub(crate) async fn ok(&mut self, action: &str) -> Request {
        let request = self.request().await.unwrap();
        assert_eq!(request.action, action);
        self.respond(Response::ok(action)).await;
        request
    }
}

/// A stream whose read or write fails with a chosen error. A read with no error gives the end
/// of the stream. A write with no error takes each byte.
pub(crate) struct Broken {
    /// The error of each read.
    pub(crate) read: Option<io::ErrorKind>,
    /// The error of each write.
    pub(crate) write: Option<io::ErrorKind>,
}

impl AsyncRead for Broken {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Ready(match self.read {
            Some(kind) => Err(kind.into()),
            None => Ok(()),
        })
    }
}

impl AsyncWrite for Broken {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(match self.write {
            Some(kind) => Err(kind.into()),
            None => Ok(bytes.len()),
        })
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
