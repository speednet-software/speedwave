use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use speedwave_browser_journal::RevokedBy;
use speedwave_browser_policy::{announced_level, announced_screenshots};
use speedwave_browser_protocol::{
    auth_transcript_hash, desktop_auth_proof, extension_auth_proof, negotiate, pair_done_proof,
    pair_transcript_hash, pairing_code, pairing_key, proofs_match, session_keys, verify_commitment,
    AuthHelloBody, Body, ByeBody, ByeReason, DesktopHelloBody, Direction, EmptyBody, ErrorBody,
    ErrorCode, ExtHelloBody, Frame, FrameId, FrameReceiver, FrameSender, Limits, Nonce,
    OpPreparedBody, OpResultBody, PairOfferBody, PairRequestBody, PairTranscript, PairingId,
    ProofBody, SessionCloseBody, SessionCloseReason, SessionId, SessionOpenBody, VersionRange,
    CAPABILITY_ACT_SCREENSHOTS, MAX_FRAME_TO_DESKTOP, MAX_FRAME_TO_EXTENSION,
};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use super::channel::{Announced, Channel, LinkCommand, OP_TIMEOUT};
use super::pairing::{PairingRecord, WINDOW};
use super::random_bytes;

const HOST_HELLO_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FRAMES_BEFORE_AUTH: usize = 16_384;

enum End {
    Closed,
    Error(ErrorCode),
    Bye(ErrorCode, ByeReason),
}

struct Hellos {
    origin: String,
    desktop_nonce: Nonce,
    desktop_hello: Vec<u8>,
    ext_hello: Vec<u8>,
    ext: ExtHelloBody,
}

pub(super) async fn serve<S>(ws: S, channel: Arc<Channel>)
where
    S: Stream<Item = Result<Message, WsError>> + Sink<Message, Error = WsError> + Unpin,
{
    let Some((_permit, id)) = channel.try_connection() else {
        log::warn!("browser bridge refused a connection: the connection limit is reached");
        return;
    };
    let mut connection = Connection {
        ws,
        channel,
        id,
        rx: FrameReceiver::new(Direction::ExtensionToDesktop),
        tx: FrameSender::new(Direction::DesktopToExtension),
        next_id: 0,
        frames_before_auth: Some(0),
    };
    let end = match connection.run().await {
        Ok(()) => End::Closed,
        Err(end) => end,
    };
    connection.finish(end).await;
}

struct Connection<S> {
    ws: S,
    channel: Arc<Channel>,
    id: u64,
    rx: FrameReceiver,
    tx: FrameSender,
    next_id: u64,
    frames_before_auth: Option<usize>,
}

impl<S> Connection<S>
where
    S: Stream<Item = Result<Message, WsError>> + Sink<Message, Error = WsError> + Unpin,
{
    async fn run(&mut self) -> Result<(), End> {
        let hellos = self.hellos().await?;
        loop {
            let frame = self.recv(HANDSHAKE_STEP_TIMEOUT).await?;
            match frame.body.clone() {
                Body::PairRequest(request) => self.pair(&hellos, request).await?,
                Body::AuthHello(auth) => {
                    let pairing = self.authenticate(&hellos, &frame, auth).await?;
                    let capabilities = &hellos.ext.capabilities;
                    return self
                        .link(
                            pairing,
                            Announced {
                                level: announced_level(capabilities),
                                screenshots: announced_screenshots(capabilities),
                            },
                            &hellos.ext.lost_sessions,
                        )
                        .await;
                }
                other => return Err(unexpected(&other)),
            }
        }
    }

    async fn hellos(&mut self) -> Result<Hellos, End> {
        let mut host_rx = FrameReceiver::new(Direction::ExtensionToDesktop);
        let text = self.next_text(HOST_HELLO_TIMEOUT).await?;
        let host = host_rx
            .receive(text.as_bytes())
            .map_err(|e| End::Error(e.code()))?;
        let Body::HostHello(host) = host.body else {
            return Err(unexpected(&host.body));
        };

        let local = VersionRange::local();
        let desktop_nonce = Nonce::new(random_bytes().map_err(End::Error)?);
        let instance = self
            .channel
            .instance()
            .map_err(|_| End::Error(ErrorCode::Internal))?;
        let (_, sent) = self
            .send(
                Body::DesktopHello(DesktopHelloBody {
                    protocol_min: local.min,
                    protocol_max: local.max,
                    desktop_version: env!("SPEEDWAVE_VERSION").to_string(),
                    capabilities: vec![CAPABILITY_ACT_SCREENSHOTS.to_string()],
                    desktop_nonce,
                    instance,
                    limits: Limits {
                        max_frame_to_extension: MAX_FRAME_TO_EXTENSION as u64,
                        max_frame_to_desktop: MAX_FRAME_TO_DESKTOP as u64,
                    },
                }),
                None,
                None,
            )
            .await?;
        let desktop_hello = FrameReceiver::new(Direction::DesktopToExtension)
            .receive(sent.as_bytes())
            .map_err(|_| End::Error(ErrorCode::Internal))?
            .mac_input();

        let frame = self.recv(HANDSHAKE_STEP_TIMEOUT).await?;
        let Body::ExtHello(ext) = frame.body.clone() else {
            return Err(unexpected(&frame.body));
        };
        let version = negotiate(
            local,
            VersionRange {
                min: ext.protocol_min,
                max: ext.protocol_max,
            },
        )
        .map_err(|side| End::Error(side.error_code()))?;
        self.rx.set_version(version);
        self.tx.set_version(version);
        Ok(Hellos {
            origin: host.origin,
            desktop_nonce,
            desktop_hello,
            ext_hello: frame.mac_input(),
            ext,
        })
    }

    async fn pair(&mut self, hellos: &Hellos, request: PairRequestBody) -> Result<(), End> {
        let exchange = self
            .channel
            .begin_exchange()
            .ok_or(End::Error(ErrorCode::PairingNotStarted))?;
        let mut guard = ExchangeGuard {
            channel: Arc::clone(&self.channel),
            exchange,
            settled: false,
        };
        let pairing_id = PairingId::new(random_bytes().map_err(End::Error)?);
        let key_pair = self
            .channel
            .pairing_key_pair(&pairing_id)
            .map_err(|_| End::Error(ErrorCode::Internal))?;
        let desktop_pub = key_pair.public_key();
        let pair_nonce = Nonce::new(random_bytes().map_err(End::Error)?);
        self.send(
            Body::PairOffer(PairOfferBody {
                pairing_id,
                desktop_pub,
                pair_nonce,
            }),
            None,
            None,
        )
        .await?;

        let frame = self.recv(WINDOW).await?;
        let Body::PairReveal(reveal) = frame.body else {
            return Err(unexpected(&frame.body));
        };
        if !verify_commitment(&request.commitment, &reveal.ext_pub, &reveal.ext_nonce) {
            return Err(End::Error(ErrorCode::BadFrame));
        }
        let shared = key_pair
            .shared_secret(&reveal.ext_pub)
            .map_err(|_| End::Error(ErrorCode::BadFrame))?;
        let t_pair = pair_transcript_hash(&PairTranscript {
            pairing_id: &pairing_id,
            ext_install_id: &hellos.ext.ext_install_id,
            origin: &hellos.origin,
            desktop_nonce: &hellos.desktop_nonce,
            ext_pub: &reveal.ext_pub,
            ext_nonce: &reveal.ext_nonce,
            desktop_pub: &desktop_pub,
            pair_nonce: &pair_nonce,
        });
        let key = pairing_key(&shared, &t_pair);
        let now = super::now_rfc3339();
        let record = PairingRecord {
            pairing_id,
            ext_install_id: hellos.ext.ext_install_id.clone(),
            origin: hellos.origin.clone(),
            label: reveal.label,
            browser: hellos.ext.browser.clone(),
            ext_pub: reveal.ext_pub,
            t_pair,
            created: now.clone(),
            last_seen: now,
        };
        let (decided, deadline) = self
            .channel
            .offer_code(exchange, pairing_code(&t_pair), record)
            .ok_or(End::Error(ErrorCode::PairingNotStarted))?;
        log::info!("browser pairing is waiting for the code");

        let outcome = tokio::select! {
            outcome = tokio::time::timeout_at(deadline.into(), decided) => outcome,
            frame = self.recv(WINDOW) => {
                return Err(match frame {
                    Ok(frame) => unexpected(&frame.body),
                    Err(end) => end,
                });
            }
        };
        guard.settled = true;
        match outcome {
            Ok(Ok(true)) => {
                self.send(
                    Body::PairDone(ProofBody {
                        proof: pair_done_proof(&key, &t_pair),
                    }),
                    Some(frame.id),
                    None,
                )
                .await?;
                Ok(())
            }
            Ok(Ok(false)) => Err(End::Error(ErrorCode::AuthFailed)),
            Ok(Err(_)) => Err(End::Error(ErrorCode::Timeout)),
            Err(_) => {
                self.channel.abandon_exchange(exchange);
                Err(End::Error(ErrorCode::Timeout))
            }
        }
    }

    async fn authenticate(
        &mut self,
        hellos: &Hellos,
        auth_frame: &Frame,
        auth: AuthHelloBody,
    ) -> Result<PairingId, End> {
        let Some(record) = self.channel.store().get(&auth.pairing_id) else {
            return Err(End::Bye(ErrorCode::PairingRevoked, ByeReason::Revoked));
        };
        let shared = self
            .channel
            .pairing_key_pair(&record.pairing_id)
            .and_then(|pair| {
                pair.shared_secret(&record.ext_pub)
                    .map_err(|e| e.to_string())
            })
            .map_err(|_| End::Error(ErrorCode::Internal))?;
        let key = pairing_key(&shared, &record.t_pair);
        let t_auth = auth_transcript_hash(
            &hellos.desktop_hello,
            &hellos.ext_hello,
            &auth_frame.mac_input(),
        );
        self.send(
            Body::AuthChallenge(ProofBody {
                proof: desktop_auth_proof(&key, &t_auth),
            }),
            Some(auth_frame.id.clone()),
            None,
        )
        .await?;
        let frame = self.recv(HANDSHAKE_STEP_TIMEOUT).await?;
        let Body::AuthResponse(response) = frame.body else {
            return Err(unexpected(&frame.body));
        };
        if !proofs_match(&extension_auth_proof(&key, &t_auth), &response.proof) {
            log::warn!("browser extension failed authentication");
            return Err(End::Bye(ErrorCode::AuthFailed, ByeReason::AuthFailed));
        }
        let keys = session_keys(&key, &t_auth);
        self.rx.authenticate(keys.extension_to_desktop);
        self.tx.authenticate(keys.desktop_to_extension);
        self.frames_before_auth = None;
        self.send(Body::AuthOk(EmptyBody {}), Some(frame.id), None)
            .await?;
        self.channel.touch(&record.pairing_id);
        log::info!("browser extension authenticated");
        Ok(record.pairing_id)
    }

    async fn link(
        &mut self,
        pairing: PairingId,
        announced: Announced,
        lost_sessions: &[SessionId],
    ) -> Result<(), End> {
        let (commands_tx, mut commands) = mpsc::unbounded_channel();
        self.channel
            .attach_link(pairing, self.id, commands_tx, announced, lost_sessions);
        let mut pending = PendingOps::default();
        let mut sweep = tokio::time::interval(OP_TIMEOUT);
        let result = loop {
            let step = tokio::select! {
                command = commands.recv() => match command {
                    None => break Ok(()),
                    Some(LinkCommand::Close) => {
                        let bye = Body::Bye(ByeBody { reason: ByeReason::Shutdown });
                        break self.send(bye, None, None).await.map(|_| ());
                    }
                    Some(LinkCommand::Send { body, session }) => {
                        self.send(body, None, session).await.map(|_| ())
                    }
                    Some(LinkCommand::OpCall { body, session, reply }) => {
                        self.send(Body::OpCall(body), None, Some(session))
                            .await
                            .map(|(id, _)| pending.insert(id, reply))
                    }
                    Some(LinkCommand::Commit { body, session, reply }) => {
                        self.send(Body::OpCommit(body), None, Some(session))
                            .await
                            .map(|(id, _)| pending.insert(id, reply))
                    }
                    Some(LinkCommand::Prepare { body, session, reply }) => {
                        self.send(Body::OpPrepare(body), None, Some(session))
                            .await
                            .map(|(id, _)| pending.insert_prepare(id, reply))
                    }
                },
                _ = sweep.tick() => {
                    pending.sweep();
                    self.channel.sweep_consents();
                    Ok(())
                }
                frame = self.next_frame() => match frame {
                    Ok(frame) => self.on_frame(&pairing, frame, &mut pending).await,
                    Err(end) => Err(end),
                },
            };
            if let Err(end) = step {
                break Err(end);
            }
        };
        self.channel.detach_link(&pairing, self.id);
        result
    }

    async fn on_frame(
        &mut self,
        pairing: &PairingId,
        frame: Frame,
        pending: &mut PendingOps,
    ) -> Result<(), End> {
        match frame.body {
            Body::SessionRequest(request) => match self
                .channel
                .request_session(pairing, &request.project_label)
            {
                Ok(grant) => {
                    if let Some(replaced) = grant.replaced {
                        self.send(
                            Body::SessionClose(SessionCloseBody {
                                reason: SessionCloseReason::Closed,
                            }),
                            None,
                            Some(replaced),
                        )
                        .await?;
                    }
                    self.send(
                        Body::SessionOpen(SessionOpenBody {
                            project_label: grant.project,
                            level: grant.level,
                            sites: grant.sites,
                            consent: grant.consent,
                        }),
                        Some(frame.id),
                        Some(grant.id.clone()),
                    )
                    .await?;
                    if let Some(pages) = grant.pages {
                        self.send(Body::SessionPages(pages), None, Some(grant.id))
                            .await?;
                    }
                }
                Err(code) => {
                    self.send(Body::Error(ErrorBody { code }), Some(frame.id), None)
                        .await?;
                }
            },
            Body::OpResult(result) => {
                if let Some(reply) = frame.re.and_then(|re| pending.take(&re)) {
                    let _ = reply.send(result);
                }
            }
            Body::OpPrepared(prepared) => {
                if let Some(reply) = frame.re.and_then(|re| pending.take_prepare(&re)) {
                    let _ = reply.send(prepared);
                }
            }
            Body::ConsentAnswer(answer) => {
                self.channel
                    .consent_answer(pairing, frame.session.as_ref(), answer);
            }
            Body::Event(event) => self.channel.event(pairing, frame.session.as_ref(), event),
            Body::SessionClose(close) => {
                self.channel
                    .extension_closed(pairing, frame.session.as_ref(), close.reason);
            }
            Body::PairRevoke(revoke) if revoke.pairing_id == *pairing => {
                let _ = self.channel.revoke(pairing, RevokedBy::Extension);
                return Err(End::Closed);
            }
            Body::Error(error) => {
                log::info!("browser extension reported {}", error.code.as_str());
            }
            Body::Bye(bye) => {
                log::info!("browser extension said bye ({})", bye.reason.as_str());
                return Err(End::Closed);
            }
            other => return Err(unexpected(&other)),
        }
        Ok(())
    }

    async fn recv(&mut self, wait: Duration) -> Result<Frame, End> {
        match tokio::time::timeout(wait, self.next_frame()).await {
            Ok(frame) => frame,
            Err(_) => Err(End::Error(ErrorCode::Timeout)),
        }
    }

    async fn next_frame(&mut self) -> Result<Frame, End> {
        let text = self.next_message().await?;
        self.rx
            .receive(text.as_bytes())
            .map_err(|e| End::Error(e.code()))
    }

    async fn next_text(&mut self, wait: Duration) -> Result<String, End> {
        tokio::time::timeout(wait, self.next_message())
            .await
            .map_err(|_| End::Closed)?
    }

    async fn next_message(&mut self) -> Result<String, End> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    if let Some(count) = self.frames_before_auth.as_mut() {
                        *count += 1;
                        if *count > MAX_FRAMES_BEFORE_AUTH {
                            log::info!(
                                "browser connection reached its frame limit before authentication; closing it"
                            );
                            return Err(End::Closed);
                        }
                    }
                    return Ok(text.to_string());
                }
                Some(Ok(Message::Binary(_))) => return Err(End::Error(ErrorCode::BadFrame)),
                Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(End::Closed),
            }
        }
    }

    async fn send(
        &mut self,
        body: Body,
        re: Option<FrameId>,
        session: Option<SessionId>,
    ) -> Result<(FrameId, String), End> {
        self.next_id += 1;
        let id = FrameId::new(format!("d{}", self.next_id))
            .map_err(|_| End::Error(ErrorCode::Internal))?;
        let text = self.tx.send(id.clone(), re, session, &body).map_err(|e| {
            log::warn!(
                "browser frame {} could not be built: {e}",
                body.frame_type().as_str()
            );
            End::Error(ErrorCode::Internal)
        })?;
        self.ws
            .send(Message::text(text.clone()))
            .await
            .map_err(|_| End::Closed)?;
        Ok((id, text))
    }

    async fn finish(&mut self, end: End) {
        match end {
            End::Closed => {}
            End::Error(code) => {
                log::info!("browser connection closed with {}", code.as_str());
                let _ = self.send(Body::Error(ErrorBody { code }), None, None).await;
            }
            End::Bye(code, reason) => {
                log::info!("browser connection closed with {}", code.as_str());
                let _ = self.send(Body::Error(ErrorBody { code }), None, None).await;
                let _ = self.send(Body::Bye(ByeBody { reason }), None, None).await;
            }
        }
        let _ = self.ws.close().await;
    }
}

#[derive(Default)]
struct PendingOps {
    results: HashMap<FrameId, oneshot::Sender<OpResultBody>>,
    prepares: HashMap<FrameId, oneshot::Sender<OpPreparedBody>>,
}

impl PendingOps {
    fn insert(&mut self, id: FrameId, reply: oneshot::Sender<OpResultBody>) {
        self.sweep();
        self.results.insert(id, reply);
    }

    fn insert_prepare(&mut self, id: FrameId, reply: oneshot::Sender<OpPreparedBody>) {
        self.sweep();
        self.prepares.insert(id, reply);
    }

    fn take(&mut self, id: &FrameId) -> Option<oneshot::Sender<OpResultBody>> {
        self.results.remove(id)
    }

    fn take_prepare(&mut self, id: &FrameId) -> Option<oneshot::Sender<OpPreparedBody>> {
        self.prepares.remove(id)
    }

    fn sweep(&mut self) {
        self.results.retain(|_, reply| !reply.is_closed());
        self.prepares.retain(|_, reply| !reply.is_closed());
    }
}

struct ExchangeGuard {
    channel: Arc<Channel>,
    exchange: u64,
    settled: bool,
}

impl Drop for ExchangeGuard {
    fn drop(&mut self) {
        if !self.settled {
            self.channel.abandon_exchange(self.exchange);
        }
    }
}

fn unexpected(body: &Body) -> End {
    log::info!(
        "browser frame {} is not expected here",
        body.frame_type().as_str()
    );
    End::Error(ErrorCode::BadFrame)
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
mod tests {
    use super::*;
    use crate::browser::channel::tests::{caller, channel};
    use serde_json::json;
    use speedwave_browser_policy::ScreenshotAccess;
    use speedwave_browser_protocol::{
        commitment, BrowserBrand, BrowserInfo, Channel as ReleaseChannel, Digest, EcdhKeyPair,
        EventBody, EventKind, ExtPolicy, HostHelloBody, InstallId, OpOutput, Origin,
        PairRevealBody, PairRevokeBody, ReadPageOutput, SessionRequestBody, TabRef,
    };
    use tokio_tungstenite::tungstenite::protocol::Role;
    use tokio_tungstenite::WebSocketStream;

    const ORIGIN: &str = "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/";

    type Client = WebSocketStream<tokio::io::DuplexStream>;

    async fn connect(channel: &Arc<Channel>) -> Client {
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let server = WebSocketStream::from_raw_socket(server_io, Role::Server, None).await;
        tokio::spawn(serve(server, Arc::clone(channel)));
        WebSocketStream::from_raw_socket(client_io, Role::Client, None).await
    }

    struct Ext {
        ws: Client,
        tx: FrameSender,
        rx: FrameReceiver,
        next: u32,
        desktop_hello: Vec<u8>,
        ext_hello: Vec<u8>,
        desktop_nonce: Nonce,
    }

    impl Ext {
        async fn hello(channel: &Arc<Channel>, pairing_id: Option<PairingId>, max: u32) -> Self {
            let mut ws = connect(channel).await;
            let host = FrameSender::new(Direction::ExtensionToDesktop)
                .send(
                    FrameId::new("h1").unwrap(),
                    None,
                    None,
                    &Body::HostHello(HostHelloBody {
                        host_version: "0.0.0".into(),
                        origin: ORIGIN.into(),
                    }),
                )
                .unwrap();
            ws.send(Message::text(host)).await.unwrap();
            let mut rx = FrameReceiver::new(Direction::DesktopToExtension);
            let hello = next_frame(&mut ws, &mut rx).await;
            let Body::DesktopHello(desktop) = &hello.body else {
                panic!("expected desktop.hello, got {:?}", hello.frame_type());
            };
            assert_eq!(desktop.protocol_max, 1);
            assert_eq!(desktop.instance.as_str().len(), 16);
            let mut ext = Self {
                ws,
                tx: FrameSender::new(Direction::ExtensionToDesktop),
                rx,
                next: 0,
                desktop_hello: hello.mac_input(),
                ext_hello: Vec::new(),
                desktop_nonce: desktop.desktop_nonce,
            };
            let sent = ext
                .send(Body::ExtHello(ExtHelloBody {
                    protocol_min: max,
                    protocol_max: max,
                    ext_version: "0.0.1".into(),
                    channel: ReleaseChannel::Dev,
                    capabilities: vec!["future-capability".into()],
                    ext_install_id: InstallId::new("0b6f9c1e-8d2a-4f3b-9c7d-5e6f7a8b9c0d").unwrap(),
                    pairing_id,
                    browser: BrowserInfo {
                        brand: BrowserBrand::new("Google Chrome").unwrap(),
                        major: 140,
                    },
                    limits: Limits {
                        max_frame_to_extension: MAX_FRAME_TO_EXTENSION as u64,
                        max_frame_to_desktop: MAX_FRAME_TO_DESKTOP as u64,
                    },
                    policy: ExtPolicy { managed: false },
                    halted: false,
                    lost_sessions: Vec::new(),
                }))
                .await;
            ext.ext_hello = mac_input_of(&sent);
            ext.tx.set_version(1);
            ext.rx.set_version(1);
            ext
        }

        async fn send(&mut self, body: Body) -> String {
            self.send_in(body, None, None).await
        }

        async fn send_in(
            &mut self,
            body: Body,
            re: Option<FrameId>,
            session: Option<SessionId>,
        ) -> String {
            self.next += 1;
            let text = self
                .tx
                .send(
                    FrameId::new(format!("e{}", self.next)).unwrap(),
                    re,
                    session,
                    &body,
                )
                .unwrap();
            self.ws.send(Message::text(text.clone())).await.unwrap();
            text
        }

        async fn recv(&mut self) -> Frame {
            next_frame(&mut self.ws, &mut self.rx).await
        }

        async fn pair(
            &mut self,
            channel: &Arc<Channel>,
            code_offset: u32,
        ) -> (PairingId, speedwave_browser_protocol::PairingKey, Digest) {
            let key_pair = EcdhKeyPair::from_scalar(&[0x11; 32]).unwrap();
            let ext_pub = key_pair.public_key();
            let ext_nonce = Nonce::new([0x22; 32]);
            self.send(Body::PairRequest(PairRequestBody {
                commitment: commitment(&ext_pub, &ext_nonce),
            }))
            .await;
            let offer = self.recv().await;
            let Body::PairOffer(offer) = offer.body else {
                panic!("expected pair.offer, got {:?}", offer.frame_type());
            };
            let install = InstallId::new("0b6f9c1e-8d2a-4f3b-9c7d-5e6f7a8b9c0d").unwrap();
            let t_pair = pair_transcript_hash(&PairTranscript {
                pairing_id: &offer.pairing_id,
                ext_install_id: &install,
                origin: ORIGIN,
                desktop_nonce: &self.desktop_nonce,
                ext_pub: &ext_pub,
                ext_nonce: &ext_nonce,
                desktop_pub: &offer.desktop_pub,
                pair_nonce: &offer.pair_nonce,
            });
            let key = pairing_key(
                &key_pair.shared_secret(&offer.desktop_pub).unwrap(),
                &t_pair,
            );
            self.send(Body::PairReveal(PairRevealBody {
                ext_pub,
                ext_nonce,
                label: "Work".into(),
            }))
            .await;
            let code: u32 = pairing_code(&t_pair).parse().unwrap();
            let typed = format!("{:06}", (code + code_offset) % 1_000_000);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                match channel.confirm_pairing(&typed) {
                    Err(e) if e.contains("waiting") && tokio::time::Instant::now() < deadline => {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    _ => break,
                }
            }
            (offer.pairing_id, key, t_pair)
        }

        async fn authenticate(
            &mut self,
            pairing_id: PairingId,
            key: &speedwave_browser_protocol::PairingKey,
        ) {
            let sent = self
                .send(Body::AuthHello(AuthHelloBody {
                    pairing_id,
                    ext_nonce: Nonce::new([0x33; 32]),
                }))
                .await;
            let t_auth =
                auth_transcript_hash(&self.desktop_hello, &self.ext_hello, &mac_input_of(&sent));
            let challenge = self.recv().await;
            let Body::AuthChallenge(challenge) = challenge.body else {
                panic!("expected auth.challenge, got {:?}", challenge.frame_type());
            };
            assert!(proofs_match(
                &desktop_auth_proof(key, &t_auth),
                &challenge.proof
            ));
            self.send(Body::AuthResponse(ProofBody {
                proof: extension_auth_proof(key, &t_auth),
            }))
            .await;
            let keys = session_keys(key, &t_auth);
            self.rx.authenticate(keys.desktop_to_extension);
            self.tx.authenticate(keys.extension_to_desktop);
            let ok = self.recv().await;
            assert_eq!(ok.frame_type().as_str(), "auth.ok");
            assert_eq!(ok.seq, Some(0));
            assert_eq!(self.project().await, Some("demo".to_string()));
        }

        async fn project(&mut self) -> Option<String> {
            let frame = self.recv().await;
            let Body::ProjectActive(active) = frame.body else {
                panic!("expected project.active, got {:?}", frame.frame_type());
            };
            assert_eq!(frame.session, None);
            active.project_label
        }
    }

    fn request(project: &str) -> Body {
        Body::SessionRequest(SessionRequestBody {
            project_label: project.into(),
        })
    }

    async fn next_frame(ws: &mut Client, rx: &mut FrameReceiver) -> Frame {
        loop {
            let message = tokio::time::timeout(Duration::from_secs(10), ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let Message::Text(text) = message {
                return rx.receive(text.as_bytes()).unwrap();
            }
        }
    }

    fn mac_input_of(sent: &str) -> Vec<u8> {
        FrameReceiver::new(Direction::ExtensionToDesktop)
            .receive(sent.as_bytes())
            .unwrap()
            .mac_input()
    }

    fn error_code(frame: &Frame) -> ErrorCode {
        match &frame.body {
            Body::Error(error) => error.code,
            other => panic!("expected an error frame, got {:?}", other.frame_type()),
        }
    }

    async fn closed(ext: &mut Ext) -> bool {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), ext.ws.next()).await {
                Ok(None | Some(Err(_)) | Some(Ok(Message::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
                Err(_) => return false,
            }
        }
    }

    #[tokio::test]
    async fn pairing_authentication_session_and_a_read_run_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        let (pairing_id, key, t_pair) = ext.pair(&channel, 0).await;
        let done = ext.recv().await;
        let Body::PairDone(done) = done.body else {
            panic!("expected pair.done");
        };
        assert!(proofs_match(&pair_done_proof(&key, &t_pair), &done.proof));
        let record = channel.store().get(&pairing_id).unwrap();
        assert_eq!(record.label, "Work");
        assert_eq!(record.origin, ORIGIN);
        assert_eq!(record.t_pair, t_pair);
        assert!(!channel.status().pairing.pending);

        ext.authenticate(pairing_id, &key).await;
        assert_eq!(channel.status().connected, vec![pairing_id]);

        ext.send(request("demo")).await;
        let open = ext.recv().await;
        let session = open.session.clone().unwrap();
        let Body::SessionOpen(open) = open.body else {
            panic!("expected session.open");
        };
        assert_eq!(open.project_label, "demo");

        let tab = TabRef::new("t1").unwrap();
        ext.send_in(
            Body::Event(EventBody {
                kind: EventKind::TabAdded,
                tab: Some(tab.clone()),
                origin: Some(Origin::new("https://example.com").unwrap()),
                title: Some("Example".into()),
                blocker: None,
            }),
            None,
            Some(session.clone()),
        )
        .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while channel.status().sessions.first().map_or(0, |s| s.tabs) == 0 {
            assert!(tokio::time::Instant::now() < deadline, "tab never added");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let shared = Arc::clone(&channel);
        let call = tokio::spawn(async move {
            shared
                .call(
                    &caller("demo", ScreenshotAccess::Disabled),
                    "readPage",
                    &json!({"tabRef": "t1", "cursor": 7}),
                )
                .await
        });
        let op = ext.recv().await;
        assert_eq!(op.session.as_ref(), Some(&session));
        let Body::OpCall(op_body) = &op.body else {
            panic!("expected op.call, got {:?}", op.frame_type());
        };
        assert_eq!(op_body.tab.as_ref(), Some(&tab));
        assert_eq!(op_body.cursor, Some(7));
        ext.send_in(
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ReadPage(ReadPageOutput {
                    tab: tab.clone(),
                    origin: Origin::new("https://example.com").unwrap(),
                    text: "Hello".into(),
                    cursor: None,
                    skipped_frames: vec![],
                    frame_origins: vec![],
                })),
                error: None,
            }),
            Some(op.id.clone()),
            Some(session.clone()),
        )
        .await;
        let result = call.await.unwrap();
        let text = result["structuredContent"]["text"].as_str().unwrap();
        assert!(text.starts_with("<untrusted-page-text-"), "{text}");
        assert!(text.contains("\nHello\n</untrusted-page-text-"), "{text}");

        assert!(channel.end_session(&pairing_id));
        let close = ext.recv().await;
        assert_eq!(close.frame_type().as_str(), "session.close");
        assert!(channel.status().sessions.is_empty());

        ext.send(Body::PairRevoke(PairRevokeBody { pairing_id }))
            .await;
        assert!(closed(&mut ext).await);
        assert!(channel.store().get(&pairing_id).is_none());
        assert!(channel.status().connected.is_empty());
    }

    async fn linked(channel: &Arc<Channel>) -> (Ext, PairingId) {
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(channel, None, 1).await;
        let (pairing_id, key, _) = ext.pair(channel, 0).await;
        ext.recv().await;
        ext.authenticate(pairing_id, &key).await;
        (ext, pairing_id)
    }

    async fn sessions_settle(channel: &Arc<Channel>, count: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while channel.status().sessions.len() != count {
            assert!(
                tokio::time::Instant::now() < deadline,
                "sessions never reached {count}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn a_session_desktop_opens_reaches_the_extension_unasked() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let (mut ext, pairing_id) = linked(&channel).await;
        channel.open_session(&pairing_id).unwrap();
        let open = ext.recv().await;
        assert_eq!(open.re, None);
        let Body::SessionOpen(body) = &open.body else {
            panic!("expected session.open, got {:?}", open.frame_type());
        };
        assert_eq!(body.project_label, "demo");
        assert!(open.session.is_some());
        assert_eq!(channel.status().sessions.len(), 1);
        assert!(channel.end_session(&pairing_id));
        let close = ext.recv().await;
        let Body::SessionClose(close_body) = &close.body else {
            panic!("expected session.close, got {:?}", close.frame_type());
        };
        assert_eq!(close_body.reason, SessionCloseReason::Ended);
        assert_eq!(close.session, open.session);
    }

    #[tokio::test]
    async fn the_extension_hears_the_active_project_and_asks_for_the_one_it_showed() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let (mut ext, _) = linked(&channel).await;
        let both: std::collections::BTreeSet<String> =
            ["demo".to_string(), "other".to_string()].into();
        channel.set_projects(Some("other".into()), both.clone());
        assert_eq!(ext.project().await, Some("other".to_string()));
        ext.send(request("demo")).await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::NoProject);
        channel.set_projects(None, both.clone());
        assert_eq!(ext.project().await, None);
        channel.set_projects(Some("demo".into()), both);
        assert_eq!(ext.project().await, Some("demo".to_string()));
        ext.send(request("demo")).await;
        let open = ext.recv().await;
        let Body::SessionOpen(body) = open.body else {
            panic!("expected session.open, got {:?}", open.frame_type());
        };
        assert_eq!(body.project_label, "demo");
    }

    #[tokio::test]
    async fn the_extension_ends_its_session_and_keeps_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let (mut ext, pairing_id) = linked(&channel).await;
        ext.send(request("demo")).await;
        let session = ext.recv().await.session.unwrap();
        ext.send_in(
            Body::SessionClose(SessionCloseBody {
                reason: SessionCloseReason::TabsClosed,
            }),
            None,
            Some(session),
        )
        .await;
        sessions_settle(&channel, 0).await;
        assert_eq!(channel.status().connected, vec![pairing_id]);
        ext.send(request("demo")).await;
        assert_eq!(ext.recv().await.frame_type().as_str(), "session.open");
        let journal =
            crate::browser::journal::test_support::audit_text(&tmp.path().join("browser"), "demo");
        assert!(journal.contains("\"reason\":\"tabs_closed\""), "{journal}");
    }

    #[tokio::test]
    async fn a_pair_request_without_an_open_window_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut ext = Ext::hello(&channel, None, 1).await;
        ext.send(Body::PairRequest(PairRequestBody {
            commitment: Digest::new([1; 32]),
        }))
        .await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::PairingNotStarted);
        assert!(closed(&mut ext).await);
    }

    #[tokio::test]
    async fn a_wrong_code_ends_the_window_and_the_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        let (pairing_id, _, _) = ext.pair(&channel, 1).await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::AuthFailed);
        assert!(closed(&mut ext).await);
        assert!(channel.store().get(&pairing_id).is_none());
        assert!(!channel.status().pairing.pending);
    }

    #[tokio::test]
    async fn an_extension_that_closes_while_the_code_is_shown_ends_the_window_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        let key_pair = EcdhKeyPair::from_scalar(&[0x11; 32]).unwrap();
        let ext_pub = key_pair.public_key();
        let ext_nonce = Nonce::new([0x22; 32]);
        ext.send(Body::PairRequest(PairRequestBody {
            commitment: commitment(&ext_pub, &ext_nonce),
        }))
        .await;
        assert_eq!(ext.recv().await.frame_type().as_str(), "pair.offer");
        ext.send(Body::PairReveal(PairRevealBody {
            ext_pub,
            ext_nonce,
            label: "Work".into(),
        }))
        .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !channel.status().pairing.unpacked && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            channel.status().pairing.unpacked,
            "Desktop waits for the code"
        );
        ext.ws.close(None).await.unwrap();
        let released = tokio::time::Instant::now() + Duration::from_secs(5);
        while channel.status().pairing.pending && tokio::time::Instant::now() < released {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !channel.status().pairing.pending,
            "the window ends when the extension cancels, not after {WINDOW:?}"
        );
        assert!(channel.confirm_pairing("000000").is_err());
    }

    #[tokio::test]
    async fn a_reveal_that_breaks_the_commitment_is_a_bad_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        ext.send(Body::PairRequest(PairRequestBody {
            commitment: Digest::new([9; 32]),
        }))
        .await;
        assert_eq!(ext.recv().await.frame_type().as_str(), "pair.offer");
        ext.send(Body::PairReveal(PairRevealBody {
            ext_pub: EcdhKeyPair::from_scalar(&[0x11; 32]).unwrap().public_key(),
            ext_nonce: Nonce::new([0x22; 32]),
            label: "Work".into(),
        }))
        .await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::BadFrame);
        assert!(closed(&mut ext).await);
        assert!(
            !channel.status().pairing.pending,
            "the window counts as failed"
        );
    }

    #[tokio::test]
    async fn an_unknown_pairing_is_told_it_was_revoked() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut ext = Ext::hello(&channel, Some(PairingId::new([5; 16])), 1).await;
        ext.send(Body::AuthHello(AuthHelloBody {
            pairing_id: PairingId::new([5; 16]),
            ext_nonce: Nonce::new([0x33; 32]),
        }))
        .await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::PairingRevoked);
        let bye = ext.recv().await;
        assert!(matches!(
            bye.body,
            Body::Bye(ByeBody {
                reason: ByeReason::Revoked
            })
        ));
    }

    #[tokio::test]
    async fn a_wrong_auth_response_fails_authentication() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut first = Ext::hello(&channel, None, 1).await;
        let (pairing_id, _, _) = first.pair(&channel, 0).await;
        first.recv().await;

        let mut ext = Ext::hello(&channel, Some(pairing_id), 1).await;
        ext.send(Body::AuthHello(AuthHelloBody {
            pairing_id,
            ext_nonce: Nonce::new([0x44; 32]),
        }))
        .await;
        assert_eq!(ext.recv().await.frame_type().as_str(), "auth.challenge");
        ext.send(Body::AuthResponse(ProofBody {
            proof: Digest::new([0; 32]),
        }))
        .await;
        assert_eq!(error_code(&ext.recv().await), ErrorCode::AuthFailed);
        let bye = ext.recv().await;
        assert!(matches!(
            bye.body,
            Body::Bye(ByeBody {
                reason: ByeReason::AuthFailed
            })
        ));
    }

    #[tokio::test]
    async fn a_newer_link_replaces_the_older_one_of_the_same_pairing() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut first = Ext::hello(&channel, None, 1).await;
        let (pairing_id, key, _) = first.pair(&channel, 0).await;
        first.recv().await;
        first.authenticate(pairing_id, &key).await;
        let mut second = Ext::hello(&channel, Some(pairing_id), 1).await;
        second.authenticate(pairing_id, &key).await;
        assert!(closed(&mut first).await);
        assert_eq!(channel.status().connected, vec![pairing_id]);
    }

    #[tokio::test]
    async fn a_reconnect_that_lost_its_session_state_gets_a_new_session() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut first = Ext::hello(&channel, None, 1).await;
        let (pairing_id, key, _) = first.pair(&channel, 0).await;
        first.recv().await;
        first.authenticate(pairing_id, &key).await;
        first.send(request("demo")).await;
        let stale = first.recv().await.session.unwrap();

        let mut second = Ext::hello(&channel, Some(pairing_id), 1).await;
        second.authenticate(pairing_id, &key).await;
        second.send(request("demo")).await;
        let close = second.recv().await;
        assert_eq!(close.frame_type().as_str(), "session.close");
        assert_eq!(close.session.as_ref(), Some(&stale));
        let open = second.recv().await;
        assert_eq!(open.frame_type().as_str(), "session.open");
        assert_ne!(open.session.as_ref(), Some(&stale));
        assert_eq!(channel.status().sessions[0].project, "demo");
        let journal =
            crate::browser::journal::test_support::audit_text(&tmp.path().join("browser"), "demo");
        assert_eq!(journal.matches("\"kind\":\"session.closed\"").count(), 1);
        assert_eq!(journal.matches("\"kind\":\"session.opened\"").count(), 2);
    }

    #[test]
    fn a_pending_op_whose_caller_gave_up_is_dropped() {
        let mut pending = PendingOps::default();
        let (waited, gave_up) = (oneshot::channel(), oneshot::channel());
        pending.insert(FrameId::new("d1").unwrap(), gave_up.0);
        pending.insert(FrameId::new("d2").unwrap(), waited.0);
        drop(gave_up.1);
        pending.sweep();
        assert!(pending.take(&FrameId::new("d1").unwrap()).is_none());
        assert!(pending.take(&FrameId::new("d2").unwrap()).is_some());
        drop(waited.1);
    }

    #[test]
    fn a_prepared_answer_goes_to_its_prepare_and_not_to_an_op_result() {
        let mut pending = PendingOps::default();
        let (prepared, result) = (oneshot::channel(), oneshot::channel());
        pending.insert_prepare(FrameId::new("d1").unwrap(), prepared.0);
        pending.insert(FrameId::new("d2").unwrap(), result.0);
        assert!(pending.take(&FrameId::new("d1").unwrap()).is_none());
        assert!(pending.take_prepare(&FrameId::new("d2").unwrap()).is_none());
        assert!(pending.take_prepare(&FrameId::new("d1").unwrap()).is_some());
        drop(prepared.1);
        drop(result.1);
        pending.sweep();
        assert!(pending.take(&FrameId::new("d2").unwrap()).is_none());
    }

    #[tokio::test]
    async fn an_authenticated_link_has_no_frame_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        let (pairing_id, key, _) = ext.pair(&channel, 0).await;
        ext.recv().await;
        ext.authenticate(pairing_id, &key).await;
        for _ in 0..=MAX_FRAMES_BEFORE_AUTH {
            ext.send(Body::Event(EventBody {
                kind: EventKind::TabRemoved,
                tab: Some(TabRef::new("t1").unwrap()),
                origin: None,
                title: None,
                blocker: None,
            }))
            .await;
        }
        ext.send(request("demo")).await;
        assert_eq!(ext.recv().await.frame_type().as_str(), "session.open");
    }

    #[tokio::test]
    async fn a_desktop_shutdown_says_bye_before_it_closes_the_link() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        channel.start_pairing().unwrap();
        let mut ext = Ext::hello(&channel, None, 1).await;
        let (pairing_id, key, _) = ext.pair(&channel, 0).await;
        ext.recv().await;
        ext.authenticate(pairing_id, &key).await;
        channel.shutdown();
        let bye = ext.recv().await;
        assert!(matches!(
            bye.body,
            Body::Bye(ByeBody {
                reason: ByeReason::Shutdown
            })
        ));
        assert!(closed(&mut ext).await);
    }

    #[tokio::test]
    async fn an_extension_with_only_a_newer_protocol_is_told_to_update_desktop() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut ext = Ext::hello(&channel, None, 2).await;
        let mut plain = FrameReceiver::new(Direction::DesktopToExtension);
        let message = tokio::time::timeout(Duration::from_secs(10), ext.ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = message else {
            panic!("expected a text frame");
        };
        assert_eq!(
            error_code(&plain.receive(text.as_bytes()).unwrap()),
            ErrorCode::UpdateDesktop
        );
    }

    #[tokio::test]
    async fn a_first_frame_other_than_host_hello_is_a_bad_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let mut ws = connect(&channel).await;
        let text = FrameSender::new(Direction::ExtensionToDesktop)
            .send(FrameId::new("x1").unwrap(), None, None, &request("demo"))
            .unwrap();
        ws.send(Message::text(text)).await.unwrap();
        let mut rx = FrameReceiver::new(Direction::DesktopToExtension);
        assert_eq!(
            error_code(&next_frame(&mut ws, &mut rx).await),
            ErrorCode::BadFrame
        );
    }

    #[tokio::test]
    async fn a_ninth_connection_is_closed_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let channel = channel(tmp.path());
        let held: Vec<_> = (0..8).map(|_| channel.try_connection().unwrap()).collect();
        let mut ws = connect(&channel).await;
        let next = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap();
        assert!(!matches!(next, Some(Ok(Message::Text(_)))));
        drop(held);
        assert!(channel.try_connection().is_some());
    }
}
