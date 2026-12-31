//! Generated protocol files.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use speedwave_remote_protocol::{
    auth_transcript_hash, device_auth_proof, pair_done_proof, pair_secret_proof,
    pair_transcript_hash, pairing_key, protocol_schema, server_auth_proof, session_keys, AeadKey,
    AnsweredOn, AuthOkBody, Block, Body, ByeBody, ByeReason, ClientHelloBody, DeviceChangedBody,
    DeviceKind, DeviceName, Digest, Direction, EcdhKeyPair, EffortLevel, EffortSetBody, EmptyBody,
    EphemeralKeyPair, ErrorBody, ErrorCode, EventKind, FrameId, FrameSender, FrameType, HelloMode,
    HistoryBody, HistoryCursor, HistoryPageBody, InstallId, Level, Message, MessageId,
    MessageSendBody, ModelId, ModelSetBody, Nonce, PairMethod, PairRequestBody, PairSecret,
    PairTranscript, PairingId, PairingKey, ProjectInfo, ProjectName, ProjectsBody, ProofBody,
    PublicKey, QrKind, QrPayload, Question, QuestionAnswerBody, QuestionOption, QueueSetBody,
    QueuedText, Role, ServerHelloBody, SessionInfo, SharedSecret, TabEventBody, TabId, TabInfo,
    TabOpenBody, TabOpenedBody, TabRefBody, TabSnapshotBody, ToolResult, ToolUseId, TurnEvent,
    TurnOrigin, TurnState, MAX_FRAME_BYTES, MAX_HANDSHAKE_FRAME_BYTES, MAX_MESSAGE_BYTES,
};
use speedwave_secure_channel::{open, push_lp, seal};

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";
const TAB: &str = "0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11";
const OTHER_TAB: &str = "5c1d9e7a-2b3f-4a6c-8d0e-1f2a3b4c5d6e";
const DEVICE_NAME: &str = "Pixel 9";
const INSTALL_ID: &str = "6f9619ff-8b86-4d01-b42d-00c04fc964ff";
const SERVER_NAME: &str = "MacBook Kamila";

fn counting(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start.wrapping_add(u8::try_from(i).unwrap()))
}

struct Scalars {
    client_nonce: u8,
    server_nonce: u8,
    client_eph: u8,
    server_eph: u8,
}

const PAIR_CONNECTION: Scalars = Scalars {
    client_nonce: 0x41,
    server_nonce: 0x61,
    client_eph: 0xc1,
    server_eph: 0xe1,
};
const AUTH_CONNECTION: Scalars = Scalars {
    client_nonce: 0xa1,
    server_nonce: 0xb1,
    client_eph: 0xd1,
    server_eph: 0xf1,
};
const OTHER_CONNECTION: Scalars = Scalars {
    client_nonce: 0xa2,
    server_nonce: 0xb2,
    client_eph: 0xd2,
    server_eph: 0xf2,
};

fn pair_of(scalar: &[u8; 32]) -> EcdhKeyPair {
    EcdhKeyPair::from_scalar(scalar).unwrap()
}

fn ephemeral(start: u8) -> EphemeralKeyPair {
    EphemeralKeyPair::from_scalar(&counting(start)).unwrap()
}

fn pairing_id() -> PairingId {
    PairingId::new([0x5a; 16])
}

fn second_pairing_id() -> PairingId {
    PairingId::new([0x6b; 16])
}

fn id(text: &str) -> FrameId {
    FrameId::new(text).unwrap()
}

fn tab(text: &str) -> TabId {
    TabId::new(text).unwrap()
}

fn model(text: &str) -> ModelId {
    ModelId::new(text).unwrap()
}

fn project() -> ProjectName {
    ProjectName::new("speedwave").unwrap()
}

fn tool_use(text: &str) -> ToolUseId {
    ToolUseId::new(text).unwrap()
}

fn aead(bytes: [u8; 32]) -> AeadKey {
    AeadKey::from_bytes(bytes)
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Pairing {
    device_scalar: [u8; 32],
    desktop_scalar: [u8; 32],
    pairing_id: PairingId,
    install_id: &'static str,
    device_name: &'static str,
    device_kind: DeviceKind,
    z: [u8; 32],
    t_pair: Digest,
    k: [u8; 32],
}

struct Connection {
    hellos: [String; 2],
    t_auth: Digest,
    z_e: [u8; 32],
    k_s2c: [u8; 32],
    k_c2s: [u8; 32],
}

struct Derived {
    pair_hellos: [String; 2],
    first: Pairing,
    second: Pairing,
    pair_secret: [u8; 32],
    pair_proof: Digest,
    pair_done: Digest,
    auth: Connection,
    other: Connection,
    device_proof: Digest,
    server_proof: Digest,
    second_device_proof: Digest,
}

fn client_hello(scalars: &Scalars, mode: HelloMode, pairing_id: Option<PairingId>) -> Body {
    Body::ClientHello(ClientHelloBody {
        protocol_min: 1,
        protocol_max: 1,
        app_version: "1.0.0".into(),
        capabilities: vec![],
        mode,
        pairing_id,
        client_nonce: Nonce::new(counting(scalars.client_nonce)),
        eph_pub: ephemeral(scalars.client_eph).public_key(),
    })
}

fn server_hello(scalars: &Scalars) -> Body {
    Body::ServerHello(ServerHelloBody {
        protocol_min: 1,
        protocol_max: 1,
        server_version: "0.24.0".into(),
        capabilities: vec![],
        server_nonce: Nonce::new(counting(scalars.server_nonce)),
        eph_pub: ephemeral(scalars.server_eph).public_key(),
    })
}

fn hello_texts(scalars: &Scalars, mode: HelloMode, pairing_id: Option<PairingId>) -> [String; 2] {
    [
        FrameSender::new(Direction::ClientToServer)
            .send(id("c1"), None, &client_hello(scalars, mode, pairing_id))
            .unwrap(),
        FrameSender::new(Direction::ServerToClient)
            .send(id("s1"), Some(id("c1")), &server_hello(scalars))
            .unwrap(),
    ]
}

fn pairing(
    device_scalar: [u8; 32],
    desktop_scalar: [u8; 32],
    pairing_id: PairingId,
    install_id: &'static str,
    device_name: &'static str,
    device_kind: DeviceKind,
    hellos: &[String; 2],
) -> Pairing {
    let device = pair_of(&device_scalar);
    let desktop = pair_of(&desktop_scalar);
    let z = desktop.shared_secret(&device.public_key()).unwrap();
    let t_pair = pair_transcript_hash(&PairTranscript {
        pairing_id: &pairing_id,
        install_id: &InstallId::new(install_id).unwrap(),
        device_name: &DeviceName::new(device_name).unwrap(),
        device_kind,
        desktop_pub: &desktop.public_key(),
        device_pub: &device.public_key(),
        client_hello_raw: hellos[0].as_bytes(),
        server_hello_raw: hellos[1].as_bytes(),
    });
    let k = pairing_key(&z, &t_pair);
    Pairing {
        device_scalar,
        desktop_scalar,
        pairing_id,
        install_id,
        device_name,
        device_kind,
        z: *z.as_bytes(),
        t_pair,
        k: *k.as_bytes(),
    }
}

fn connection(scalars: &Scalars, k: &PairingKey) -> Connection {
    let hellos = hello_texts(scalars, HelloMode::Auth, None);
    let t_auth = auth_transcript_hash(hellos[0].as_bytes(), hellos[1].as_bytes());
    let z_e = ephemeral(scalars.client_eph)
        .agree(&ephemeral(scalars.server_eph).public_key())
        .unwrap();
    let z_e_bytes = *z_e.as_bytes();
    let keys = session_keys(k, z_e, &t_auth);
    Connection {
        hellos,
        t_auth,
        z_e: z_e_bytes,
        k_s2c: *keys.server_to_client.as_bytes(),
        k_c2s: *keys.client_to_server.as_bytes(),
    }
}

fn derive() -> Derived {
    let pair_hellos = hello_texts(&PAIR_CONNECTION, HelloMode::Pair, Some(pairing_id()));
    let first = pairing(
        counting(0x01),
        counting(0x21),
        pairing_id(),
        INSTALL_ID,
        DEVICE_NAME,
        DeviceKind::Phone,
        &pair_hellos,
    );
    let second = pairing(
        counting(0x71),
        counting(0x51),
        second_pairing_id(),
        "3b241101-e2bb-4255-8caf-4136c566a962",
        "Galaxy Tab",
        DeviceKind::Tablet,
        &pair_hellos,
    );
    let pair_secret = counting(0x81);
    let k = PairingKey::from_bytes(first.k);
    let k_second = PairingKey::from_bytes(second.k);
    let auth = connection(&AUTH_CONNECTION, &k);
    let other = connection(&OTHER_CONNECTION, &k);
    Derived {
        pair_proof: pair_secret_proof(&PairSecret::new(pair_secret), &first.t_pair),
        pair_done: pair_done_proof(&k, &first.t_pair),
        device_proof: device_auth_proof(&k, &auth.t_auth),
        server_proof: server_auth_proof(&k, &auth.t_auth),
        second_device_proof: device_auth_proof(&k_second, &auth.t_auth),
        pair_hellos,
        first,
        second,
        pair_secret,
        auth,
        other,
    }
}

fn key_json(scalar: &[u8; 32]) -> Value {
    let public = pair_of(scalar).public_key();
    let raw = public.as_bytes();
    json!({
        "scalar": base64url(scalar),
        "public": public.to_text(),
        "jwk": {
            "kty": "EC",
            "crv": "P-256",
            "d": base64url(scalar),
            "x": base64url(&raw[1..33]),
            "y": base64url(&raw[33..65]),
        },
    })
}

fn pairing_json(p: &Pairing) -> Value {
    json!({
        "device_key": key_json(&p.device_scalar),
        "desktop_key": key_json(&p.desktop_scalar),
        "pairing_id": p.pairing_id.to_text(),
        "install_id": p.install_id,
        "device_name": p.device_name,
        "device_kind": p.device_kind.as_str(),
        "z": base64url(&p.z),
        "t_pair": p.t_pair.to_text(),
        "k": base64url(&p.k),
    })
}

fn connection_json(scalars: &Scalars, c: &Connection) -> Value {
    json!({
        "client_nonce": base64url(&counting(scalars.client_nonce)),
        "server_nonce": base64url(&counting(scalars.server_nonce)),
        "client_eph_key": key_json(&counting(scalars.client_eph)),
        "server_eph_key": key_json(&counting(scalars.server_eph)),
        "client_hello": c.hellos[0],
        "server_hello": c.hellos[1],
        "t_auth": c.t_auth.to_text(),
        "z_e": base64url(&c.z_e),
        "k_s2c": base64url(&c.k_s2c),
        "k_c2s": base64url(&c.k_c2s),
    })
}

fn aad(version: u32, seq: u64) -> Vec<u8> {
    let mut out = b"speedwave-remote-frame-v1".to_vec();
    push_lp(&mut out, version.to_string().as_bytes());
    push_lp(&mut out, seq.to_string().as_bytes());
    out
}

fn nonce_of(seq: u64) -> Vec<u8> {
    let mut out = vec![0u8; 4];
    out.extend_from_slice(&seq.to_be_bytes());
    out
}

fn sealed_text(key: &[u8; 32], version: u32, seq: u64, inner: &str) -> String {
    let sealed = seal(&aead(*key), seq, &aad(version, seq), inner.as_bytes()).unwrap();
    format!(
        "{{\"v\":{version},\"seq\":{seq},\"ct\":\"{}\"}}",
        base64url(&sealed)
    )
}

fn open_frame(key: &[u8; 32], frame: &str) -> String {
    let outer: Value = serde_json::from_str(frame).unwrap();
    let version = u32::try_from(outer["v"].as_u64().unwrap()).unwrap();
    let seq = outer["seq"].as_u64().unwrap();
    let sealed = URL_SAFE_NO_PAD
        .decode(outer["ct"].as_str().unwrap())
        .unwrap();
    let plain = open(&aead(*key), seq, &aad(version, seq), &sealed).unwrap();
    String::from_utf8(plain).unwrap()
}

fn key_bytes(d: &Derived, direction: Direction) -> &[u8; 32] {
    match direction {
        Direction::ServerToClient => &d.auth.k_s2c,
        Direction::ClientToServer => &d.auth.k_c2s,
    }
}

fn key_name(direction: Direction) -> &'static str {
    match direction {
        Direction::ServerToClient => "k_s2c",
        Direction::ClientToServer => "k_c2s",
    }
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::ClientToServer => "client_to_server",
        Direction::ServerToClient => "server_to_client",
    }
}

fn authenticated_sender(d: &Derived, direction: Direction) -> FrameSender {
    let mut sender = FrameSender::new(direction);
    sender.authenticate(aead(*key_bytes(d, direction))).unwrap();
    sender
}

fn crypto_vector(d: &Derived) -> Value {
    let mut sealed = Vec::new();
    for (direction, bodies) in [
        (
            Direction::ServerToClient,
            vec![("s3", None, auth_ok()), ("s4", Some("c3"), projects())],
        ),
        (
            Direction::ClientToServer,
            vec![
                ("c3", None, Body::ProjectsList(EmptyBody {})),
                ("c4", None, tab_open()),
            ],
        ),
    ] {
        let mut sender = authenticated_sender(d, direction);
        for (seq, (frame_id, re, body)) in bodies.into_iter().enumerate() {
            let seq = u64::try_from(seq).unwrap();
            let frame = sender.send(id(frame_id), re.map(id), &body).unwrap();
            let outer: Value = serde_json::from_str(&frame).unwrap();
            sealed.push(json!({
                "direction": direction_name(direction),
                "key": key_name(direction),
                "seq": seq,
                "nonce": base64url(&nonce_of(seq)),
                "aad": base64url(&aad(1, seq)),
                "plaintext": open_frame(key_bytes(d, direction), &frame),
                "ciphertext": outer["ct"],
                "frame": frame,
            }));
        }
    }
    json!({
        "description": "Test-only keys, nonces and secrets. Binary values are base64url without padding. The pairing connection and the authentication connection use their own nonces and ephemeral keys; the other connection has the same K and other nonces and ephemeral keys.",
        "pair_secret": base64url(&d.pair_secret),
        "pair_secret_proof": d.pair_proof.to_text(),
        "pair_done_proof": d.pair_done.to_text(),
        "pairing": pairing_json(&d.first),
        "second_pairing": {
            "pairing": pairing_json(&d.second),
            "device_auth_proof": d.second_device_proof.to_text(),
        },
        "pair_connection": {
            "client_nonce": base64url(&counting(PAIR_CONNECTION.client_nonce)),
            "server_nonce": base64url(&counting(PAIR_CONNECTION.server_nonce)),
            "client_eph_key": key_json(&counting(PAIR_CONNECTION.client_eph)),
            "server_eph_key": key_json(&counting(PAIR_CONNECTION.server_eph)),
            "client_hello": d.pair_hellos[0],
            "server_hello": d.pair_hellos[1],
        },
        "auth_connection": connection_json(&AUTH_CONNECTION, &d.auth),
        "other_connection": connection_json(&OTHER_CONNECTION, &d.other),
        "device_auth_proof": d.device_proof.to_text(),
        "server_auth_proof": d.server_proof.to_text(),
        "sealed_frames": sealed,
    })
}

fn auth_ok() -> Body {
    Body::AuthOk(AuthOkBody {
        level: Level::Full,
        server_name: SERVER_NAME.into(),
    })
}

fn tab_open() -> Body {
    Body::TabOpen(TabOpenBody {
        project: project(),
        model: None,
    })
}

fn tab_ref(text: &str) -> TabRefBody {
    TabRefBody { tab_id: tab(text) }
}

fn session_info(model_id: &str, effort: &str, read_only: bool, turn: TurnState) -> SessionInfo {
    SessionInfo {
        project: project(),
        tab_id: tab(TAB),
        title: "Refaktor modułu czatu".into(),
        model: model(model_id),
        effort: EffortLevel::new(effort).unwrap(),
        read_only,
        turn,
        queued: None,
    }
}

fn text_message(message_id: &str, role: Role, text: &str) -> Message {
    Message {
        id: MessageId::new(message_id).unwrap(),
        role,
        blocks: vec![Block::Text { text: text.into() }],
    }
}

fn projects() -> Body {
    Body::Projects(ProjectsBody {
        projects: vec![ProjectInfo {
            name: project(),
            read_only: false,
            tabs: vec![TabInfo {
                tab_id: tab(TAB),
                title: "Refaktor modułu czatu".into(),
                model: model("claude-opus-4-1"),
                turn: TurnState::Running,
                queued: false,
            }],
        }],
    })
}

fn snapshot() -> Body {
    Body::TabSnapshot(TabSnapshotBody {
        session: session_info("claude-opus-4-1", "high", false, TurnState::Running),
        messages: vec![
            Message {
                id: MessageId::new("m41").unwrap(),
                role: Role::User,
                blocks: vec![
                    Block::Text {
                        text: "Przenieś parser do runtime".into(),
                    },
                    Block::Image {},
                ],
            },
            Message {
                id: MessageId::new("m42").unwrap(),
                role: Role::Assistant,
                blocks: vec![
                    Block::Thinking {
                        text: "Najpierw testy.".into(),
                    },
                    Block::Tool {
                        tool_id: tool_use("toolu_01"),
                        name: "Bash".into(),
                        input_json: "{\"command\":\"ls\"}".into(),
                        result: Some(ToolResult {
                            text: "src\ntests".into(),
                            is_error: false,
                            truncated: false,
                        }),
                    },
                    Block::Text {
                        text: "Gotowe.".into(),
                    },
                ],
            },
        ],
        older: Some(HistoryCursor::new("cD00MQ").unwrap()),
        turn: vec![
            TurnEvent::TurnStarted {
                origin: TurnOrigin::User,
            },
            TurnEvent::Text {
                text: "Sprawdzam".into(),
            },
        ],
        truncated: false,
    })
}

fn events() -> Vec<TurnEvent> {
    vec![
        TurnEvent::TurnStarted {
            origin: TurnOrigin::User,
        },
        TurnEvent::UserMessage {
            message: text_message("m43", Role::User, "Dodaj test dla pustej strony"),
        },
        TurnEvent::Text {
            text: " plik po pliku".into(),
        },
        TurnEvent::Thinking {
            text: "Pusta strona to brak kursora.".into(),
        },
        TurnEvent::ToolStarted {
            tool_id: tool_use("toolu_02"),
            name: "Edit".into(),
        },
        TurnEvent::ToolInput {
            tool_id: tool_use("toolu_02"),
            input_json: "{\"file_path\":\"src/history.rs\"}".into(),
        },
        TurnEvent::ToolResult {
            tool_id: tool_use("toolu_02"),
            text: "ok".into(),
            is_error: false,
            truncated: false,
        },
        TurnEvent::QuestionAsked {
            tool_use_id: tool_use("toolu_07"),
            questions: vec![Question {
                question: "Który wariant?".into(),
                header: "Wariant".into(),
                options: vec![
                    QuestionOption {
                        label: "A".into(),
                        value: "Wariant A".into(),
                    },
                    QuestionOption {
                        label: "B".into(),
                        value: "Wariant B".into(),
                    },
                ],
                multi_select: false,
            }],
        },
        TurnEvent::QuestionAnswered {
            tool_use_id: tool_use("toolu_07"),
            question_index: 0,
            answered_on: AnsweredOn::Device,
            device_name: Some(DeviceName::new(DEVICE_NAME).unwrap()),
        },
        TurnEvent::QueueChanged {
            queued: Some(QueuedText {
                text: "Potem uruchom clippy".into(),
            }),
        },
        TurnEvent::SessionChanged {
            session: session_info("claude-sonnet-4-5", "medium", true, TurnState::Idle),
        },
        TurnEvent::TurnError {
            text: "API Error: overloaded".into(),
            turn_ended: true,
        },
        TurnEvent::TurnEnded {
            model: model("claude-opus-4-1"),
        },
    ]
}

struct Valid {
    name: String,
    direction: Direction,
    id: &'static str,
    re: Option<&'static str>,
    body: Body,
    sealed: bool,
}

fn valid(
    name: &str,
    direction: Direction,
    id: &'static str,
    re: Option<&'static str>,
    body: Body,
    sealed: bool,
) -> Valid {
    Valid {
        name: name.into(),
        direction,
        id,
        re,
        body,
        sealed,
    }
}

fn proof_body(proof: &Digest) -> ProofBody {
    ProofBody { proof: *proof }
}

fn valid_cases(d: &Derived) -> Vec<Valid> {
    use Direction::{ClientToServer as ToServer, ServerToClient as ToClient};
    let device_pub: PublicKey = pair_of(&d.first.device_scalar).public_key();
    let mut cases = vec![
        valid(
            "client.hello",
            ToServer,
            "c1",
            None,
            client_hello(&PAIR_CONNECTION, HelloMode::Pair, Some(pairing_id())),
            false,
        ),
        valid(
            "client.hello auth",
            ToServer,
            "c1",
            None,
            client_hello(&AUTH_CONNECTION, HelloMode::Auth, None),
            false,
        ),
        valid(
            "client.hello with an unknown capability",
            ToServer,
            "c1",
            None,
            match client_hello(&AUTH_CONNECTION, HelloMode::Auth, None) {
                Body::ClientHello(hello) => Body::ClientHello(ClientHelloBody {
                    capabilities: vec!["future.capability".into()],
                    ..hello
                }),
                other => other,
            },
            false,
        ),
        valid(
            "server.hello",
            ToClient,
            "s1",
            Some("c1"),
            server_hello(&PAIR_CONNECTION),
            false,
        ),
        valid(
            "pair.request",
            ToServer,
            "c2",
            None,
            Body::PairRequest(PairRequestBody {
                method: PairMethod::Qr,
                install_id: InstallId::new(INSTALL_ID).unwrap(),
                device_name: DeviceName::new(DEVICE_NAME).unwrap(),
                device_kind: DeviceKind::Phone,
                device_pub,
                proof: d.pair_proof,
            }),
            false,
        ),
        valid(
            "pair.done",
            ToClient,
            "s2",
            Some("c2"),
            Body::PairDone(proof_body(&d.pair_done)),
            false,
        ),
        valid(
            "auth.proof",
            ToServer,
            "c2",
            Some("s1"),
            Body::AuthProof(proof_body(&d.device_proof)),
            false,
        ),
        valid(
            "auth.confirm",
            ToClient,
            "s2",
            Some("c2"),
            Body::AuthConfirm(proof_body(&d.server_proof)),
            false,
        ),
        valid(
            "error",
            ToClient,
            "s2",
            Some("c2"),
            Body::Error(ErrorBody {
                code: ErrorCode::AuthFailed,
            }),
            false,
        ),
        valid(
            "bye",
            ToClient,
            "s2",
            None,
            Body::Bye(ByeBody {
                reason: ByeReason::AuthFailed,
            }),
            false,
        ),
        valid("auth.ok", ToClient, "s3", None, auth_ok(), true),
        valid(
            "projects.list",
            ToServer,
            "c3",
            None,
            Body::ProjectsList(EmptyBody {}),
            true,
        ),
        valid("projects", ToClient, "s4", Some("c3"), projects(), true),
        valid("tab.open", ToServer, "c4", None, tab_open(), true),
        valid(
            "tab.opened",
            ToClient,
            "s5",
            Some("c4"),
            Body::TabOpened(TabOpenedBody {
                project: project(),
                tab_id: tab(OTHER_TAB),
            }),
            true,
        ),
        valid(
            "tab.close",
            ToServer,
            "c5",
            None,
            Body::TabClose(tab_ref(OTHER_TAB)),
            true,
        ),
        valid(
            "ok",
            ToClient,
            "s6",
            Some("c5"),
            Body::Ok(EmptyBody {}),
            true,
        ),
        valid(
            "tab.subscribe",
            ToServer,
            "c6",
            None,
            Body::TabSubscribe(tab_ref(TAB)),
            true,
        ),
        valid("tab.snapshot", ToClient, "s7", Some("c6"), snapshot(), true),
        valid(
            "tab.unsubscribe",
            ToServer,
            "c7",
            None,
            Body::TabUnsubscribe(tab_ref(TAB)),
            true,
        ),
        valid(
            "history.page",
            ToServer,
            "c8",
            None,
            Body::HistoryPage(HistoryPageBody {
                tab_id: tab(TAB),
                before: HistoryCursor::new("cD00MQ").unwrap(),
                limit: 30,
            }),
            true,
        ),
        valid(
            "history",
            ToClient,
            "s8",
            Some("c8"),
            Body::History(HistoryBody {
                tab_id: tab(TAB),
                messages: vec![text_message("m40", Role::Assistant, "Plan zapisany.")],
                older: None,
            }),
            true,
        ),
    ];
    for event in events() {
        cases.push(valid(
            &format!("tab.event {}", event.kind()),
            ToClient,
            "s9",
            None,
            Body::TabEvent(TabEventBody {
                tab_id: tab(TAB),
                event,
            }),
            true,
        ));
    }
    cases.extend([
        valid(
            "tab.closed",
            ToClient,
            "s10",
            None,
            Body::TabClosed(tab_ref(OTHER_TAB)),
            true,
        ),
        valid(
            "message.send",
            ToServer,
            "c9",
            None,
            Body::MessageSend(MessageSendBody {
                tab_id: tab(TAB),
                text: "Dodaj test dla pustej strony".into(),
            }),
            true,
        ),
        valid(
            "queue.set",
            ToServer,
            "c10",
            None,
            Body::QueueSet(QueueSetBody {
                tab_id: tab(TAB),
                text: "Potem uruchom clippy".into(),
            }),
            true,
        ),
        valid(
            "queue.cancel",
            ToServer,
            "c11",
            None,
            Body::QueueCancel(tab_ref(TAB)),
            true,
        ),
        valid(
            "turn.stop",
            ToServer,
            "c12",
            None,
            Body::TurnStop(tab_ref(TAB)),
            true,
        ),
        valid(
            "question.answer",
            ToServer,
            "c13",
            None,
            Body::QuestionAnswer(QuestionAnswerBody {
                tab_id: tab(TAB),
                tool_use_id: tool_use("toolu_07"),
                question_index: 0,
                answer: "Wariant A".into(),
            }),
            true,
        ),
        valid(
            "model.set",
            ToServer,
            "c14",
            None,
            Body::ModelSet(ModelSetBody {
                tab_id: tab(TAB),
                model: model("claude-sonnet-4-5"),
            }),
            true,
        ),
        valid(
            "effort.set",
            ToServer,
            "c15",
            None,
            Body::EffortSet(EffortSetBody {
                tab_id: tab(TAB),
                level: EffortLevel::new("medium").unwrap(),
            }),
            true,
        ),
        valid(
            "device.changed",
            ToClient,
            "s11",
            None,
            Body::DeviceChanged(DeviceChangedBody { level: Level::Read }),
            true,
        ),
        valid(
            "error sealed",
            ToClient,
            "s12",
            Some("c13"),
            Body::Error(ErrorBody {
                code: ErrorCode::QuestionAlreadyAnswered,
            }),
            true,
        ),
        valid(
            "bye sealed",
            ToClient,
            "s13",
            None,
            Body::Bye(ByeBody {
                reason: ByeReason::Revoked,
            }),
            true,
        ),
    ]);
    cases
}

fn valid_entry(d: &Derived, case: &Valid) -> Value {
    let mut sender = if case.sealed {
        authenticated_sender(d, case.direction)
    } else {
        FrameSender::new(case.direction)
    };
    let frame = sender
        .send(id(case.id), case.re.map(id), &case.body)
        .unwrap();
    let frame_type = case.body.frame_type();
    let after: &[&str] = match frame_type {
        FrameType::PairRequest => &["client.hello"],
        FrameType::AuthProof => &["client.hello auth"],
        FrameType::PairDone | FrameType::AuthConfirm => &["server.hello"],
        _ => &[],
    };
    json!({
        "name": case.name,
        "direction": direction_name(case.direction),
        "stage": if case.sealed { "session" } else { "handshake" },
        "after": after,
        "frame": frame,
        "inner": case.sealed.then(|| open_frame(key_bytes(d, case.direction), &frame)),
        "key": case.sealed.then(|| key_name(case.direction)),
        "seq": case.sealed.then_some(0),
        "required_level": frame_type.required_level().map(Level::as_str),
    })
}

fn valid_frames(d: &Derived) -> Vec<Value> {
    valid_cases(d)
        .iter()
        .map(|case| valid_entry(d, case))
        .collect()
}

fn entry<'a>(valid: &'a [Value], name: &str) -> &'a Value {
    valid.iter().find(|f| f["name"] == name).unwrap()
}

fn frame_of(valid: &[Value], name: &str) -> String {
    entry(valid, name)["frame"].as_str().unwrap().to_string()
}

fn inner_of(valid: &[Value], name: &str) -> String {
    entry(valid, name)["inner"].as_str().unwrap().to_string()
}

fn invalid(
    name: &str,
    direction: Direction,
    key: Option<&str>,
    frames: Vec<String>,
    code: ErrorCode,
) -> Value {
    json!({
        "name": name,
        "direction": direction_name(direction),
        "stage": if key.is_some() { "session" } else { "handshake" },
        "key": key,
        "frames": frames,
        "pad_to_bytes": null,
        "expected_error": code.as_str(),
    })
}

fn padded(mut case: Value, bytes: usize) -> Value {
    case["pad_to_bytes"] = json!(bytes);
    case
}

fn as_array(text: &str, keys: &[&str]) -> String {
    let object: Value = serde_json::from_str(text).unwrap();
    Value::Array(keys.iter().map(|key| object[*key].clone()).collect()).to_string()
}

fn flip_first_ct_char(frame: &str) -> String {
    let at = frame.find("\"ct\":\"").unwrap() + "\"ct\":\"".len();
    let first = &frame[at..=at];
    let other = if first == "A" { "B" } else { "A" };
    format!("{}{other}{}", &frame[..at], &frame[at + 1..])
}

fn invalid_frames(valid: &[Value], d: &Derived) -> Vec<Value> {
    use Direction::{ClientToServer as ToServer, ServerToClient as ToClient};
    use ErrorCode::{BadFrame, BadTag, FrameTooLarge};
    let k_c2s = Some("k_c2s");
    let k_s2c = Some("k_s2c");
    let pair_hello = frame_of(valid, "client.hello");
    let pair_request = frame_of(valid, "pair.request");
    let question_answered_inner = inner_of(valid, "tab.event question.answered");
    let auth_hello = frame_of(valid, "client.hello auth");
    let server_hello = frame_of(valid, "server.hello");
    let auth_proof = frame_of(valid, "auth.proof");
    let auth_confirm = frame_of(valid, "auth.confirm");
    let projects_list = frame_of(valid, "projects.list");
    let projects_list_inner = inner_of(valid, "projects.list");
    let projects_inner = inner_of(valid, "projects");
    let snapshot_inner = inner_of(valid, "tab.snapshot");
    let history_page_inner = inner_of(valid, "history.page");
    let message_send_inner = inner_of(valid, "message.send");
    let text_event_inner = inner_of(valid, "tab.event text");
    let turn_started_inner = inner_of(valid, "tab.event turn.started");
    let seal_c2s = |inner: &str| sealed_text(&d.auth.k_c2s, 1, 0, inner);
    let seal_s2c = |inner: &str| sealed_text(&d.auth.k_s2c, 1, 0, inner);
    let history_limit =
        |limit: u32| history_page_inner.replacen("\"limit\":30", &format!("\"limit\":{limit}"), 1);
    let repeated_id = auth_proof.replacen("\"id\":\"c2\"", "\"id\":\"c1\"", 1);
    let long_text = "a".repeat(MAX_MESSAGE_BYTES + 1);
    let mut second_send = authenticated_sender(d, ToServer);
    second_send
        .send(id("c3"), None, &Body::ProjectsList(EmptyBody {}))
        .unwrap();
    let second_frame = second_send
        .send(id("c4"), None, &Body::ProjectsList(EmptyBody {}))
        .unwrap();
    let other_connection_frame = sealed_text(&d.other.k_c2s, 1, 0, &projects_list_inner);
    let reflected_frame = sealed_text(&d.auth.k_c2s, 1, 0, &projects_list_inner);
    let mut cases = vec![
        invalid(
            "unknown key in the handshake envelope",
            ToServer,
            None,
            vec![pair_hello.replacen("{\"v\":1,", "{\"x\":1,\"v\":1,", 1)],
            BadFrame,
        ),
        invalid(
            "unknown key in the sealed envelope",
            ToServer,
            k_c2s,
            vec![projects_list.replacen("{\"v\":1,", "{\"x\":1,\"v\":1,", 1)],
            BadFrame,
        ),
        invalid(
            "unknown key in the inner frame",
            ToServer,
            k_c2s,
            vec![seal_c2s(&projects_list_inner.replacen("{\"type\"", "{\"x\":1,\"type\"", 1))],
            BadFrame,
        ),
        invalid(
            "pair.request with a right-to-left override in the device name",
            ToServer,
            None,
            vec![
                pair_hello.clone(),
                pair_request.replacen("Pixel 9", "Pixel\\u202e9", 1),
            ],
            BadFrame,
        ),
        invalid(
            "pair.request with a bidirectional isolate in the device name",
            ToServer,
            None,
            vec![
                pair_hello.clone(),
                pair_request.replacen("Pixel 9", "Pixel\\u20669", 1),
            ],
            BadFrame,
        ),
        invalid(
            "pair.request with a zero-width space in the device name",
            ToServer,
            None,
            vec![
                pair_hello.clone(),
                pair_request.replacen("Pixel 9", "Pixel\\u200b9", 1),
            ],
            BadFrame,
        ),
        invalid(
            "question.answered with a right-to-left override in the device name",
            ToClient,
            k_s2c,
            vec![seal_s2c(&question_answered_inner.replacen("Pixel 9", "Pixel\\u202e9", 1))],
            BadFrame,
        ),
        invalid(
            "unknown key in a body",
            ToServer,
            None,
            vec![pair_hello.replacen("\"body\":{", "\"body\":{\"x\":1,", 1)],
            BadFrame,
        ),
        invalid(
            "unknown key in a nested body object",
            ToClient,
            k_s2c,
            vec![seal_s2c(&snapshot_inner.replacen("\"project\":\"speedwave\"", "\"x\":1,\"project\":\"speedwave\"", 1))],
            BadFrame,
        ),
        invalid(
            "unknown key in a turn event",
            ToClient,
            k_s2c,
            vec![seal_s2c(&text_event_inner.replacen("\"kind\":\"text\"", "\"x\":1,\"kind\":\"text\"", 1))],
            BadFrame,
        ),
        invalid(
            "missing key in the handshake envelope",
            ToServer,
            None,
            vec![pair_hello.replacen("\"re\":null,", "", 1)],
            BadFrame,
        ),
        invalid(
            "missing key in the sealed envelope",
            ToServer,
            k_c2s,
            vec![projects_list.replacen("\"seq\":0,", "", 1)],
            BadFrame,
        ),
        invalid(
            "missing key in the inner frame",
            ToServer,
            k_c2s,
            vec![seal_c2s(&projects_list_inner.replacen("\"re\":null,", "", 1))],
            BadFrame,
        ),
        invalid(
            "missing key in a body",
            ToServer,
            None,
            vec![pair_hello.replacen("\"capabilities\":[],", "", 1)],
            BadFrame,
        ),
        invalid(
            "duplicate key in the handshake envelope",
            ToServer,
            None,
            vec![pair_hello.replacen("{\"v\":1,", "{\"v\":1,\"v\":1,", 1)],
            BadFrame,
        ),
        invalid(
            "duplicate key in the sealed envelope",
            ToServer,
            k_c2s,
            vec![projects_list.replacen("{\"v\":1,", "{\"v\":1,\"v\":1,", 1)],
            BadFrame,
        ),
        invalid(
            "duplicate key in the inner frame",
            ToServer,
            k_c2s,
            vec![seal_c2s(&projects_list_inner.replacen("{\"type\"", "{\"id\":\"c3\",\"type\"", 1))],
            BadFrame,
        ),
        invalid(
            "duplicate key in a body",
            ToServer,
            None,
            vec![pair_hello.replacen("\"body\":{", "\"body\":{\"mode\":\"pair\",", 1)],
            BadFrame,
        ),
        invalid(
            "duplicate key in a nested body object",
            ToClient,
            k_s2c,
            vec![seal_s2c(&projects_inner.replacen("\"read_only\":false", "\"read_only\":false,\"read_only\":false", 1))],
            BadFrame,
        ),
        invalid(
            "unknown frame type",
            ToServer,
            None,
            vec![pair_hello.replacen("\"client.hello\"", "\"client.hellos\"", 1)],
            BadFrame,
        ),
        invalid(
            "unknown inner frame type",
            ToServer,
            k_c2s,
            vec![seal_c2s(&projects_list_inner.replacen("\"projects.list\"", "\"projects.lists\"", 1))],
            BadFrame,
        ),
        invalid(
            "unknown value of a closed list in a body",
            ToServer,
            None,
            vec![pair_hello.replacen("\"mode\":\"pair\"", "\"mode\":\"scan\"", 1)],
            BadFrame,
        ),
        invalid(
            "unknown value of a closed list in a turn event",
            ToClient,
            k_s2c,
            vec![seal_s2c(&turn_started_inner.replacen("\"origin\":\"user\"", "\"origin\":\"robot\"", 1))],
            BadFrame,
        ),
        invalid(
            "unknown error code",
            ToClient,
            None,
            vec![frame_of(valid, "error").replacen("AUTH_FAILED", "AUTH_BROKEN", 1)],
            BadFrame,
        ),
        invalid(
            "unknown turn event kind",
            ToClient,
            k_s2c,
            vec![seal_s2c(&text_event_inner.replacen("\"kind\":\"text\"", "\"kind\":\"texts\"", 1))],
            BadFrame,
        ),
        invalid(
            "type in the wrong direction",
            ToServer,
            None,
            vec![server_hello.clone()],
            BadFrame,
        ),
        invalid(
            "inner type in the wrong direction",
            ToServer,
            k_c2s,
            vec![seal_c2s(&projects_inner)],
            BadFrame,
        ),
        invalid(
            "session type in a plain frame",
            ToServer,
            None,
            vec![pair_hello
                .replacen("\"client.hello\"", "\"projects.list\"", 1)
                .replacen(&pair_hello[pair_hello.find("\"body\":").unwrap()..], "\"body\":{}}", 1)],
            BadFrame,
        ),
        invalid(
            "sealed frame before auth.ok",
            ToServer,
            None,
            vec![projects_list.clone()],
            BadFrame,
        ),
        invalid(
            "plain frame after auth.ok",
            ToServer,
            k_c2s,
            vec![pair_hello.clone()],
            BadFrame,
        ),
        invalid(
            "plain error after auth.ok",
            ToClient,
            k_s2c,
            vec![frame_of(valid, "error")],
            BadFrame,
        ),
        invalid(
            "handshake type in a sealed frame",
            ToClient,
            k_s2c,
            vec![seal_s2c(
                "{\"type\":\"auth.confirm\",\"id\":\"s2\",\"re\":null,\"body\":{\"proof\":\"RSJ4vTyLQxxb7sGM433LBS8k2Xmr438rqMiEuTHOjJo\"}}",
            )],
            BadFrame,
        ),
        invalid(
            "repeated id before auth.ok",
            ToServer,
            None,
            vec![auth_hello.clone(), repeated_id],
            BadFrame,
        ),
        invalid(
            "client.hello in auth mode with a pairing id",
            ToServer,
            None,
            vec![auth_hello.replacen(
                "\"pairing_id\":null",
                "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
                1,
            )],
            BadFrame,
        ),
        invalid(
            "client.hello in pair mode without a pairing id",
            ToServer,
            None,
            vec![pair_hello.replacen(
                "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
                "\"pairing_id\":null",
                1,
            )],
            BadFrame,
        ),
        invalid(
            "repeated hello",
            ToServer,
            None,
            vec![
                pair_hello.clone(),
                pair_hello.replacen("\"id\":\"c1\"", "\"id\":\"c9\"", 1),
            ],
            BadFrame,
        ),
        invalid(
            "repeated hello to the client",
            ToClient,
            None,
            vec![
                server_hello.clone(),
                server_hello.replacen("\"id\":\"s1\"", "\"id\":\"s9\"", 1),
            ],
            BadFrame,
        ),
        invalid(
            "auth.proof before client.hello",
            ToServer,
            None,
            vec![auth_proof],
            BadFrame,
        ),
        invalid(
            "pair.request before client.hello",
            ToServer,
            None,
            vec![frame_of(valid, "pair.request")],
            BadFrame,
        ),
        invalid(
            "pair.done before server.hello",
            ToClient,
            None,
            vec![frame_of(valid, "pair.done")],
            BadFrame,
        ),
        invalid(
            "auth.confirm before server.hello",
            ToClient,
            None,
            vec![auth_confirm],
            BadFrame,
        ),
        invalid(
            "client.hello whose v is not protocol_max",
            ToServer,
            None,
            vec![pair_hello.replacen("{\"v\":1,", "{\"v\":2,", 1)],
            BadFrame,
        ),
        invalid(
            "server.hello whose v is not protocol_max",
            ToClient,
            None,
            vec![server_hello.replacen("{\"v\":1,", "{\"v\":2,", 1)],
            BadFrame,
        ),
        invalid(
            "padded base64url",
            ToServer,
            None,
            vec![pair_hello.replacen(
                "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
                "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg==\"",
                1,
            )],
            BadFrame,
        ),
        invalid(
            "frame id outside the charset",
            ToServer,
            None,
            vec![pair_hello.replacen("\"id\":\"c1\"", "\"id\":\"c 1\"", 1)],
            BadFrame,
        ),
        invalid(
            "handshake envelope as an array",
            ToServer,
            None,
            vec![as_array(&pair_hello, &["v", "type", "id", "re", "body"])],
            BadFrame,
        ),
        invalid(
            "sealed envelope as an array",
            ToServer,
            k_c2s,
            vec![as_array(&projects_list, &["v", "seq", "ct"])],
            BadFrame,
        ),
        invalid(
            "inner frame as an array",
            ToServer,
            k_c2s,
            vec![seal_c2s(&as_array(&projects_list_inner, &["type", "id", "re", "body"]))],
            BadFrame,
        ),
        invalid(
            "body that is not an object",
            ToServer,
            None,
            vec![pair_hello.replacen(
                &pair_hello[pair_hello.find("\"body\":").unwrap()..],
                "\"body\":[]}",
                1,
            )],
            BadFrame,
        ),
        invalid(
            "ciphertext that is not base64url",
            ToServer,
            k_c2s,
            vec![projects_list.replacen("\"ct\":\"", "\"ct\":\"+", 1)],
            BadFrame,
        ),
        invalid(
            "history.page with a limit of 0",
            ToServer,
            k_c2s,
            vec![seal_c2s(&history_limit(0))],
            BadFrame,
        ),
        invalid(
            "history.page with a limit of 31",
            ToServer,
            k_c2s,
            vec![seal_c2s(&history_limit(31))],
            BadFrame,
        ),
        invalid(
            "message text over the limit",
            ToServer,
            k_c2s,
            vec![seal_c2s(&message_send_inner.replacen(
                "Dodaj test dla pustej strony",
                &long_text,
                1,
            ))],
            BadFrame,
        ),
        invalid(
            "bad tag",
            ToServer,
            k_c2s,
            vec![flip_first_ct_char(&projects_list)],
            BadTag,
        ),
        invalid(
            "wrong seq",
            ToServer,
            k_c2s,
            vec![second_frame],
            BadTag,
        ),
        invalid(
            "repeated frame",
            ToServer,
            k_c2s,
            vec![projects_list.clone(), projects_list.clone()],
            BadTag,
        ),
        invalid(
            "frame from another connection",
            ToServer,
            k_c2s,
            vec![other_connection_frame],
            BadTag,
        ),
        invalid(
            "reflected frame",
            ToClient,
            k_s2c,
            vec![reflected_frame],
            BadTag,
        ),
        padded(
            invalid(
                "handshake frame over 4096 bytes",
                ToServer,
                None,
                vec![pair_hello.clone()],
                FrameTooLarge,
            ),
            MAX_HANDSHAKE_FRAME_BYTES + 1,
        ),
        padded(
            invalid(
                "handshake frame over 4096 bytes to the client",
                ToClient,
                None,
                vec![server_hello],
                FrameTooLarge,
            ),
            MAX_HANDSHAKE_FRAME_BYTES + 1,
        ),
        padded(
            invalid(
                "frame over 4 MiB",
                ToServer,
                k_c2s,
                vec![projects_list],
                FrameTooLarge,
            ),
            MAX_FRAME_BYTES + 1,
        ),
        padded(
            invalid(
                "frame over 4 MiB to the client",
                ToClient,
                k_s2c,
                vec![frame_of(valid, "projects")],
                FrameTooLarge,
            ),
            MAX_FRAME_BYTES + 1,
        ),
        padded(
            invalid(
                "sealed frame over 4096 bytes before auth.ok",
                ToServer,
                None,
                vec![frame_of(valid, "projects.list")],
                FrameTooLarge,
            ),
            MAX_HANDSHAKE_FRAME_BYTES + 1,
        ),
    ];
    cases.sort_by_key(|case| case["name"].as_str().map(str::to_string));
    cases
}

fn qr_payload(d: &Derived) -> QrPayload {
    QrPayload {
        v: 1,
        kind: QrKind::Pair,
        method: Some(PairMethod::Qr),
        pairing_id: Some(d.first.pairing_id),
        pair_secret: Some(PairSecret::new(d.pair_secret)),
        desktop_pub: Some(pair_of(&d.first.desktop_scalar).public_key()),
        addrs: vec![speedwave_remote_protocol::HostAddr::new("192.168.1.20").unwrap()],
        port: 49213,
        name: SERVER_NAME.into(),
    }
}

fn locate_payload() -> QrPayload {
    QrPayload {
        v: 1,
        kind: QrKind::Locate,
        method: None,
        pairing_id: None,
        pair_secret: None,
        desktop_pub: None,
        addrs: vec![
            speedwave_remote_protocol::HostAddr::new("192.168.1.20").unwrap(),
            speedwave_remote_protocol::HostAddr::new("fd00::20").unwrap(),
        ],
        port: 49213,
        name: SERVER_NAME.into(),
    }
}

fn qr_vector(d: &Derived) -> Value {
    let pair = qr_payload(d).to_text();
    let locate = locate_payload().to_text();
    let with = |text: &str, from: &str, to: &str| text.replacen(from, to, 1);
    let secret_values = [
        ("method", "\"method\":null", "\"method\":\"qr\""),
        (
            "pairing_id",
            "\"pairing_id\":null",
            "\"pairing_id\":\"WlpaWlpaWlpaWlpaWlpaWg\"",
        ),
        (
            "pair_secret",
            "\"pair_secret\":null",
            "\"pair_secret\":\"gYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6A\"",
        ),
        (
            "desktop_pub",
            "\"desktop_pub\":null",
            "\"desktop_pub\":\"BB8UAUa_sbJR-E9N2-DUzc_Xev2YSpUg41eUAh-DErue7JlaCLH6dwTfPcwLUKlmUmP7dxH5X5-KRJxQluR8iSs\"",
        ),
    ];
    let mut rejected: Vec<Value> = Vec::new();
    for (key, null, value) in secret_values {
        rejected.push(json!({
            "name": format!("pair code with {key} of null"),
            "text": pair.replacen(&value_of(&pair, key), &format!("\"{key}\":null"), 1),
            "expected_error": "PairFieldMissing",
        }));
        rejected.push(json!({
            "name": format!("locate code with {key}"),
            "text": with(&locate, null, value),
            "expected_error": "LocateFieldPresent",
        }));
    }
    let nine: Vec<String> = (1..=9).map(|i| format!("\"10.0.0.{i}\"")).collect();
    rejected.extend([
        json!({
            "name": "no address",
            "text": with(&locate, "[\"192.168.1.20\",\"fd00::20\"]", "[]"),
            "expected_error": "AddrCount",
        }),
        json!({
            "name": "nine addresses",
            "text": with(&locate, "[\"192.168.1.20\",\"fd00::20\"]", &format!("[{}]", nine.join(","))),
            "expected_error": "AddrCount",
        }),
        json!({
            "name": "address with a host name",
            "text": with(&locate, "\"fd00::20\"", "\"example.com\""),
            "expected_error": "Malformed",
        }),
        json!({
            "name": "address with a zone",
            "text": with(&locate, "\"fd00::20\"", "\"fe80::1%en0\""),
            "expected_error": "Malformed",
        }),
        json!({
            "name": "port 0",
            "text": with(&locate, "\"port\":49213", "\"port\":0"),
            "expected_error": "PortZero",
        }),
        json!({
            "name": "fields as an array",
            "text": as_array(&locate, &["v", "kind", "method", "pairing_id", "pair_secret", "desktop_pub", "addrs", "port", "name"]),
            "expected_error": "Malformed",
        }),
        json!({
            "name": "unknown key",
            "text": with(&locate, "{\"v\":1,", "{\"x\":1,\"v\":1,"),
            "expected_error": "Malformed",
        }),
        json!({
            "name": "missing key",
            "text": with(&locate, "\"port\":49213,", ""),
            "expected_error": "Malformed",
        }),
        json!({
            "name": "repeated key",
            "text": with(&locate, "{\"v\":1,", "{\"v\":1,\"v\":1,"),
            "expected_error": "Malformed",
        }),
    ]);
    json!({
        "description": "QR texts of the Desktop. The pair code carries the test pair_secret of crypto-v1.json; a real code carries a fresh secret.",
        "valid": [
            { "name": "pair", "text": pair.as_str() },
            { "name": "locate", "text": locate.as_str() },
        ],
        "invalid": rejected,
    })
}

fn value_of(text: &str, key: &str) -> String {
    let parsed: Value = serde_json::from_str(text).unwrap();
    format!("\"{key}\":{}", parsed[key])
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

fn check_generated(relative: &str, content: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    if std::env::var_os(REGENERATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
    } else {
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            committed == content,
            "{relative} differs from what the types produce; regenerate it with \
             `{REGENERATE_ENV}=1 cargo test -p speedwave-remote-protocol --test generated` and commit it"
        );
    }
}

#[test]
fn the_schema_file_is_current() {
    check_generated(
        "schema/remote-protocol-v1.schema.json",
        &pretty(&protocol_schema()),
    );
}

#[test]
fn the_fixture_files_are_current() {
    let d = derive();
    let valid = valid_frames(&d);
    let invalid = invalid_frames(&valid, &d);
    check_generated("fixtures/crypto-v1.json", &pretty(&crypto_vector(&d)));
    check_generated("fixtures/frames-valid.json", &pretty(&Value::Array(valid)));
    check_generated(
        "fixtures/frames-invalid.json",
        &pretty(&Value::Array(invalid)),
    );
    check_generated("fixtures/qr-v1.json", &pretty(&qr_vector(&d)));
}

#[test]
fn no_frame_in_the_fixtures_carries_a_secret() {
    let d = derive();
    let valid = valid_frames(&d);
    let invalid = invalid_frames(&valid, &d);
    let crypto = crypto_vector(&d);
    let mut frames: Vec<String> = d.pair_hellos.to_vec();
    frames.extend(d.auth.hellos.iter().cloned());
    frames.extend(d.other.hellos.iter().cloned());
    frames.extend(
        valid
            .iter()
            .map(|f| f["frame"].as_str().unwrap().to_string()),
    );
    frames.extend(
        valid
            .iter()
            .filter_map(|f| f["inner"].as_str().map(str::to_string)),
    );
    for case in &invalid {
        frames.extend(
            case["frames"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f.as_str().unwrap().to_string()),
        );
    }
    for sealed in crypto["sealed_frames"].as_array().unwrap() {
        frames.push(sealed["frame"].as_str().unwrap().to_string());
        frames.push(sealed["plaintext"].as_str().unwrap().to_string());
    }
    let secrets: Vec<(&str, [u8; 32])> = vec![
        ("K", d.first.k),
        ("K of the second pairing", d.second.k),
        ("Z", d.first.z),
        ("Z of the second pairing", d.second.z),
        ("Z_e", d.auth.z_e),
        ("Z_e of the other connection", d.other.z_e),
        ("k_s2c", d.auth.k_s2c),
        ("k_c2s", d.auth.k_c2s),
        ("k_s2c of the other connection", d.other.k_s2c),
        ("k_c2s of the other connection", d.other.k_c2s),
        ("device scalar", d.first.device_scalar),
        ("desktop scalar", d.first.desktop_scalar),
        ("second device scalar", d.second.device_scalar),
        ("second desktop scalar", d.second.desktop_scalar),
        ("pair secret", d.pair_secret),
        (
            "pair client ephemeral scalar",
            counting(PAIR_CONNECTION.client_eph),
        ),
        (
            "pair server ephemeral scalar",
            counting(PAIR_CONNECTION.server_eph),
        ),
        (
            "auth client ephemeral scalar",
            counting(AUTH_CONNECTION.client_eph),
        ),
        (
            "auth server ephemeral scalar",
            counting(AUTH_CONNECTION.server_eph),
        ),
    ];
    for (name, secret) in secrets {
        for form in [base64url(&secret), hex(&secret)] {
            for frame in &frames {
                assert!(!frame.contains(&form), "{name} appears in a frame");
            }
        }
    }
}

#[test]
fn the_vector_gives_both_sides_the_same_secrets() {
    let d = derive();
    let device = pair_of(&d.first.device_scalar);
    let desktop = pair_of(&d.first.desktop_scalar);
    let from_device = device.shared_secret(&desktop.public_key()).unwrap();
    assert_eq!(from_device.as_bytes(), &d.first.z);
    let client = ephemeral(AUTH_CONNECTION.client_eph);
    let server = ephemeral(AUTH_CONNECTION.server_eph);
    let from_server: SharedSecret = server.agree(&client.public_key()).unwrap();
    assert_eq!(from_server.as_bytes(), &d.auth.z_e);
    assert_ne!(d.auth.k_s2c, d.auth.k_c2s);
    assert_ne!(d.auth.k_s2c, d.other.k_s2c);
    assert_ne!(d.first.k, d.second.k);
    assert_eq!(EventKind::ALL.len(), events().len());
}
