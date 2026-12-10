use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::mpsc;
use std::time::Duration;

use speedwave_browser_protocol::{
    Body, Direction, ErrorBody, ErrorCode, FrameId, FrameSender, HostHelloBody, BRIDGE_AUTH_HEADER,
    MAX_FRAME_TO_DESKTOP, MAX_FRAME_TO_EXTENSION,
};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::framing::{read_message, write_message};
use crate::locate::BridgeLock;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const HOST_HELLO_ID: &str = "host-hello";
const HOST_ERROR_ID: &str = "host-error";

pub(crate) type Bridge = WebSocket<TcpStream>;

#[derive(Debug)]
pub(crate) enum RelayError {
    Framing,
    NotText,
    WebSocket,
}

pub(crate) fn connect(lock: &BridgeLock) -> Option<Bridge> {
    let stream = TcpStream::connect_timeout(&lock.addr, CONNECT_TIMEOUT).ok()?;
    stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT)).ok()?;
    let mut request = format!("ws://{}/", lock.addr).into_client_request().ok()?;
    request
        .headers_mut()
        .insert(BRIDGE_AUTH_HEADER, HeaderValue::from_str(&lock.token).ok()?);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_TO_EXTENSION))
        .max_frame_size(Some(MAX_FRAME_TO_EXTENSION));
    let (bridge, _) =
        tungstenite::client::client_with_config(request, stream, Some(config)).ok()?;
    Some(bridge)
}

pub(crate) fn host_hello(origin: &str) -> String {
    let body = Body::HostHello(HostHelloBody {
        host_version: env!("SPEEDWAVE_VERSION").to_string(),
        origin: origin.to_string(),
    });
    frame(Direction::ExtensionToDesktop, HOST_HELLO_ID, &body)
}

pub(crate) fn not_connected_error() -> String {
    let body = Body::Error(ErrorBody {
        code: ErrorCode::BrowserNotConnected,
    });
    frame(Direction::DesktopToExtension, HOST_ERROR_ID, &body)
}

fn frame(direction: Direction, id: &str, body: &Body) -> String {
    FrameId::new(id)
        .ok()
        .and_then(|id| FrameSender::new(direction).send(id, None, None, body).ok())
        .unwrap_or_default()
}

pub(crate) fn relay(
    mut bridge: Bridge,
    hello: String,
    mut extension_in: impl Read + Send + 'static,
    extension_out: &mut impl Write,
) -> Result<(), RelayError> {
    bridge
        .send(Message::text(hello))
        .map_err(|_| RelayError::WebSocket)?;
    bridge
        .get_mut()
        .set_read_timeout(Some(POLL_INTERVAL))
        .map_err(|_| RelayError::WebSocket)?;
    let (to_bridge, from_extension) = mpsc::channel();
    std::thread::spawn(move || loop {
        let next = read_message(&mut extension_in, MAX_FRAME_TO_DESKTOP);
        let done = !matches!(next, Ok(Some(_)));
        if to_bridge.send(next).is_err() || done {
            break;
        }
    });
    loop {
        loop {
            match from_extension.try_recv() {
                Ok(Ok(Some(bytes))) => {
                    let text = String::from_utf8(bytes).map_err(|_| RelayError::NotText)?;
                    bridge
                        .send(Message::text(text))
                        .map_err(|_| RelayError::WebSocket)?;
                }
                Ok(Ok(None)) | Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = bridge.close(None);
                    let _ = bridge.flush();
                    return Ok(());
                }
                Ok(Err(_)) => return Err(RelayError::Framing),
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
        match bridge.read() {
            Ok(Message::Text(text)) => {
                write_message(extension_out, text.as_bytes(), MAX_FRAME_TO_EXTENSION)
                    .map_err(|_| RelayError::Framing)?;
            }
            Ok(Message::Binary(_)) => return Err(RelayError::NotText),
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                return Ok(())
            }
            Err(_) => return Err(RelayError::WebSocket),
        }
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap freely"
)]
mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpListener};
    use std::sync::{Arc, Mutex};
    use tungstenite::handshake::server::{Request, Response};

    struct ChannelReader {
        rx: mpsc::Receiver<Vec<u8>>,
        pending: Vec<u8>,
    }

    impl Read for ChannelReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pending.is_empty() {
                match self.rx.recv() {
                    Ok(bytes) => self.pending = bytes,
                    Err(_) => return Ok(0),
                }
            }
            let n = buf.len().min(self.pending.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }
    }

    fn native(body: &str) -> Vec<u8> {
        let mut out = Vec::new();
        write_message(&mut out, body.as_bytes(), usize::MAX).unwrap();
        out
    }

    fn parse(text: &str) -> serde_json::Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn host_hello_carries_the_origin_and_the_host_version_without_seq_or_mac() {
        let frame = parse(&host_hello("chrome-extension://abc/"));
        assert_eq!(frame["type"], "host.hello");
        assert_eq!(frame["id"], HOST_HELLO_ID);
        assert!(frame["seq"].is_null());
        assert!(frame["mac"].is_null());
        let body = parse(frame["body"].as_str().unwrap());
        assert_eq!(body["origin"], "chrome-extension://abc/");
        assert_eq!(body["host_version"], env!("SPEEDWAVE_VERSION"));
    }

    #[test]
    fn the_not_connected_frame_is_an_error_with_its_code() {
        let frame = parse(&not_connected_error());
        assert_eq!(frame["type"], "error");
        assert_eq!(frame["id"], HOST_ERROR_ID);
        assert_eq!(
            parse(frame["body"].as_str().unwrap()),
            serde_json::json!({"code": "BROWSER_NOT_CONNECTED"})
        );
    }

    #[test]
    fn connect_fails_when_nothing_listens() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let lock = BridgeLock {
            addr,
            token: "t".into(),
        };
        assert!(connect(&lock).is_none());
    }

    #[test]
    fn relay_passes_frames_both_ways_with_the_token_and_without_an_origin() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr: SocketAddr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_by_server = Arc::clone(&seen);
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept_hdr(stream, |req: &Request, resp: Response| {
                let token = req
                    .headers()
                    .get(BRIDGE_AUTH_HEADER)
                    .map(|v| v.to_str().unwrap().to_string());
                assert_eq!(token.as_deref(), Some("bridge-token"));
                assert!(req.headers().get("origin").is_none());
                Ok(resp)
            })
            .unwrap();
            for _ in 0..2 {
                let text = ws.read().unwrap().into_text().unwrap().to_string();
                seen_by_server.lock().unwrap().push(text);
            }
            ws.send(Message::text("{\"from\":\"desktop\"}")).unwrap();
            ws.close(None).unwrap();
            while ws.read().is_ok() {}
        });

        let lock = BridgeLock {
            addr,
            token: "bridge-token".into(),
        };
        let bridge = connect(&lock).expect("connect to the test bridge");
        let (tx, rx) = mpsc::channel();
        tx.send(native("{\"from\":\"extension\"}")).unwrap();
        let mut out = Vec::new();
        relay(
            bridge,
            host_hello("chrome-extension://abc/"),
            ChannelReader {
                rx,
                pending: Vec::new(),
            },
            &mut out,
        )
        .unwrap();
        server.join().unwrap();
        drop(tx);

        let seen = seen.lock().unwrap();
        assert_eq!(parse(&seen[0])["type"], "host.hello");
        assert_eq!(seen[1], "{\"from\":\"extension\"}");
        assert_eq!(out, native("{\"from\":\"desktop\"}"));
    }

    #[test]
    fn relay_ends_when_the_extension_closes_its_input() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            let mut texts = 0;
            while let Ok(message) = ws.read() {
                if message.is_text() {
                    texts += 1;
                }
            }
            texts
        });
        let bridge = connect(&BridgeLock {
            addr,
            token: "t".into(),
        })
        .unwrap();
        let mut out = Vec::new();
        relay(bridge, host_hello(""), io::empty(), &mut out).unwrap();
        assert_eq!(server.join().unwrap(), 1);
        assert!(out.is_empty());
    }

    #[test]
    fn a_frame_from_desktop_over_the_extension_limit_ends_the_relay() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.read().unwrap();
            let _ = ws.send(Message::text("x".repeat(MAX_FRAME_TO_EXTENSION + 1)));
            while ws.read().is_ok() {}
        });
        let bridge = connect(&BridgeLock {
            addr,
            token: "t".into(),
        })
        .unwrap();
        let (_tx, rx) = mpsc::channel::<Vec<u8>>();
        let mut out = Vec::new();
        let result = relay(
            bridge,
            host_hello(""),
            ChannelReader {
                rx,
                pending: Vec::new(),
            },
            &mut out,
        );
        assert!(result.is_err());
        assert!(out.is_empty());
        drop(result);
        server.join().unwrap();
    }
}
