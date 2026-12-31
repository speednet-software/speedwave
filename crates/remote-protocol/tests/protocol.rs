//! Protocol tests over the fixtures.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::collections::BTreeSet;
use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::Value;
use speedwave_remote_protocol::{
    auth_transcript_hash, desktop_pairing_key_pair, device_auth_proof, match_device_proof,
    pair_done_proof, pair_secret_proof, pair_transcript_hash, pairing_key, proofs_match,
    server_auth_proof, session_keys, AeadKey, Body, Bytes, DeviceKind, DeviceName, Digest,
    Direction, EcdhKeyPair, EmptyBody, EphemeralKeyPair, ErrorCode, FrameError, FrameId,
    FrameReceiver, FrameSender, FrameType, InstallId, Level, PairMethod, PairRequestBody,
    PairTranscript, PairingId, PairingKey, PublicKey, QrPayload, SharedSecret, MAX_FRAME_BYTES,
    MAX_HANDSHAKE_FRAME_BYTES, MAX_PAIRINGS,
};
use speedwave_secure_channel::{push_lp, seal};

fn fixture(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap()
}

fn bytes32(value: &Value, key: &str) -> [u8; 32] {
    *Bytes::<32>::from_text(text(value, key)).unwrap().as_bytes()
}

fn id(text: &str) -> FrameId {
    FrameId::new(text).unwrap()
}

fn direction(value: &Value) -> Direction {
    match text(value, "direction") {
        "client_to_server" => Direction::ClientToServer,
        "server_to_client" => Direction::ServerToClient,
        other => panic!("unknown direction {other}"),
    }
}

fn key(crypto: &Value, case: &Value) -> Option<AeadKey> {
    case["key"]
        .as_str()
        .map(|name| AeadKey::from_bytes(bytes32(&crypto["auth_connection"], name)))
}

fn receiver(crypto: &Value, case: &Value) -> FrameReceiver {
    let mut receiver = FrameReceiver::new(direction(case));
    if let Some(key) = key(crypto, case) {
        receiver.authenticate(key).unwrap();
    }
    receiver
}

fn pair_of(key: &Value) -> EcdhKeyPair {
    EcdhKeyPair::from_scalar(&bytes32(key, "scalar")).unwrap()
}

fn ephemeral(key: &Value) -> EphemeralKeyPair {
    EphemeralKeyPair::from_scalar(&bytes32(key, "scalar")).unwrap()
}

fn digest(value: &Value, key: &str) -> Digest {
    Digest::from_text(text(value, key)).unwrap()
}

fn transcript_of<'a>(
    p: &'a Value,
    pairing_id: &'a PairingId,
    install_id: &'a InstallId,
    device_name: &'a DeviceName,
    desktop_pub: &'a PublicKey,
    device_pub: &'a PublicKey,
    hellos: &'a [String; 2],
) -> PairTranscript<'a> {
    PairTranscript {
        pairing_id,
        install_id,
        device_name,
        device_kind: DeviceKind::from_wire(text(p, "device_kind")).unwrap(),
        desktop_pub,
        device_pub,
        client_hello_raw: hellos[0].as_bytes(),
        server_hello_raw: hellos[1].as_bytes(),
    }
}

fn t_pair_of(c: &Value, p: &Value) -> Digest {
    let pairing_id = PairingId::from_text(text(p, "pairing_id")).unwrap();
    let install_id = InstallId::new(text(p, "install_id")).unwrap();
    let device_name = DeviceName::new(text(p, "device_name")).unwrap();
    let desktop_pub = pair_of(&p["desktop_key"]).public_key();
    let device_pub = pair_of(&p["device_key"]).public_key();
    let hellos = [
        text(&c["pair_connection"], "client_hello").to_string(),
        text(&c["pair_connection"], "server_hello").to_string(),
    ];
    pair_transcript_hash(&transcript_of(
        p,
        &pairing_id,
        &install_id,
        &device_name,
        &desktop_pub,
        &device_pub,
        &hellos,
    ))
}

fn k_of(c: &Value, p: &Value) -> PairingKey {
    let z = pair_of(&p["device_key"])
        .shared_secret(&pair_of(&p["desktop_key"]).public_key())
        .unwrap();
    pairing_key(&z, &t_pair_of(c, p))
}

fn session(c: &Value, connection: &str, k: &PairingKey) -> (Digest, AeadKey, AeadKey) {
    let conn = &c[connection];
    let t_auth = auth_transcript_hash(
        text(conn, "client_hello").as_bytes(),
        text(conn, "server_hello").as_bytes(),
    );
    let z_e: SharedSecret = ephemeral(&conn["client_eph_key"])
        .agree(&ephemeral(&conn["server_eph_key"]).public_key())
        .unwrap();
    let keys = session_keys(k, &z_e, &t_auth);
    (t_auth, keys.server_to_client, keys.client_to_server)
}

fn ping(sender: &mut FrameSender, frame_id: &str) -> String {
    sender
        .send(id(frame_id), None, &Body::ProjectsList(EmptyBody {}))
        .unwrap()
}

fn authenticated(c: &Value, direction: Direction) -> (FrameSender, FrameReceiver) {
    let name = match direction {
        Direction::ClientToServer => "k_c2s",
        Direction::ServerToClient => "k_s2c",
    };
    let key = || AeadKey::from_bytes(bytes32(&c["auth_connection"], name));
    let mut sender = FrameSender::new(direction);
    sender.authenticate(key()).unwrap();
    let mut receiver = FrameReceiver::new(direction);
    receiver.authenticate(key()).unwrap();
    (sender, receiver)
}

fn code_of(result: Result<impl std::fmt::Debug, FrameError>) -> &'static str {
    result.unwrap_err().code().as_str()
}

#[test]
fn every_valid_frame_is_accepted_and_rebuilt_byte_for_byte() {
    let crypto = fixture("crypto-v1.json");
    let valid = fixture("frames-valid.json");
    let mut types_seen = BTreeSet::new();
    let mut events_seen = BTreeSet::new();
    for case in valid.as_array().unwrap() {
        let name = text(case, "name");
        let frame_text = text(case, "frame");
        let mut receiver = ready_receiver(&crypto, &valid, case);
        let frame = receiver
            .receive(frame_text.as_bytes())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        types_seen.insert(frame.frame_type());
        if let Body::TabEvent(body) = &frame.body {
            events_seen.insert(body.event.kind());
        }
        assert_eq!(frame.seq, case["seq"].as_u64(), "{name}: seq of the frame");
        assert_eq!(
            frame.frame_type().required_level().map(Level::as_str),
            case["required_level"].as_str(),
            "{name}: required level"
        );
        let mut sender = FrameSender::new(direction(case));
        if let Some(key) = key(&crypto, case) {
            sender.authenticate(key).unwrap();
        }
        let rebuilt = sender
            .send(frame.id.clone(), frame.re.clone(), &frame.body)
            .unwrap();
        assert_eq!(rebuilt, frame_text, "{name}");
    }
    assert_eq!(types_seen.len(), FrameType::ALL.len());
    assert_eq!(
        events_seen.len(),
        speedwave_remote_protocol::EventKind::ALL.len()
    );
}

fn ready_receiver(crypto: &Value, valid: &Value, case: &Value) -> FrameReceiver {
    let mut receiver = receiver(crypto, case);
    for earlier in case["after"].as_array().unwrap() {
        receiver
            .receive(frame_of(valid, earlier.as_str().unwrap()).as_bytes())
            .unwrap_or_else(|e| panic!("{}: earlier frame refused: {e}", text(case, "name")));
    }
    receiver
}

fn frame_of<'a>(valid: &'a Value, name: &str) -> &'a str {
    let case = valid
        .as_array()
        .unwrap()
        .iter()
        .find(|case| text(case, "name") == name)
        .unwrap();
    text(case, "frame")
}

fn array_of(text: &str, keys: &[&str]) -> String {
    let object: Value = serde_json::from_str(text).unwrap();
    Value::Array(keys.iter().map(|key| object[*key].clone()).collect()).to_string()
}

fn sealed_array_text(key: &AeadKey, inner_array: &str) -> String {
    let mut aad = b"speedwave-remote-frame-v1".to_vec();
    push_lp(&mut aad, b"1");
    push_lp(&mut aad, b"0");
    let sealed = seal(key, 0, &aad, inner_array.as_bytes()).unwrap();
    format!(
        "{{\"v\":1,\"seq\":0,\"ct\":\"{}\"}}",
        URL_SAFE_NO_PAD.encode(sealed)
    )
}

#[test]
fn every_strict_parser_refuses_the_array_form_of_what_it_reads() {
    let crypto = fixture("crypto-v1.json");
    let valid = fixture("frames-valid.json");
    let mut bodies = BTreeSet::new();
    for case in valid.as_array().unwrap() {
        let name = text(case, "name");
        let frame_text = text(case, "frame");
        let frame = ready_receiver(&crypto, &valid, case)
            .receive(frame_text.as_bytes())
            .unwrap();
        let body: Value = serde_json::from_str(&frame.body.to_text().unwrap()).unwrap();
        let fields = Value::Array(body.as_object().unwrap().values().cloned().collect());
        assert!(
            Body::parse(frame.frame_type(), &fields.to_string()).is_err(),
            "{name}: body"
        );
        bodies.insert(frame.frame_type());
        let array = match key(&crypto, case) {
            None => array_of(frame_text, &["v", "type", "id", "re", "body"]),
            Some(_) => array_of(frame_text, &["v", "seq", "ct"]),
        };
        assert_eq!(
            ready_receiver(&crypto, &valid, case)
                .receive(array.as_bytes())
                .err()
                .map(|e| e.code().as_str()),
            Some("BAD_FRAME"),
            "{name}: envelope"
        );
        if let Some(key) = key(&crypto, case) {
            let inner = array_of(text(case, "inner"), &["type", "id", "re", "body"]);
            let forged = sealed_array_text(&key, &inner);
            assert_eq!(
                ready_receiver(&crypto, &valid, case)
                    .receive(forged.as_bytes())
                    .err()
                    .map(|e| e.code().as_str()),
                Some("BAD_FRAME"),
                "{name}: inner frame"
            );
        }
    }
    assert_eq!(bodies.len(), FrameType::ALL.len());
    let qr = fixture("qr-v1.json");
    for case in qr["valid"].as_array().unwrap() {
        let array = array_of(
            text(case, "text"),
            &[
                "v",
                "kind",
                "method",
                "pairing_id",
                "pair_secret",
                "desktop_pub",
                "addrs",
                "port",
                "name",
            ],
        );
        assert_eq!(
            QrPayload::parse(&array),
            Err(speedwave_remote_protocol::QrError::Malformed),
            "{}",
            text(case, "name")
        );
    }
}

#[test]
fn every_invalid_frame_fails_with_its_code() {
    let crypto = fixture("crypto-v1.json");
    let invalid = fixture("frames-invalid.json");
    for case in invalid.as_array().unwrap() {
        let name = text(case, "name");
        let mut frames: Vec<String> = case["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect();
        if let Some(size) = case["pad_to_bytes"].as_u64() {
            let last = frames.last_mut().unwrap();
            let size = usize::try_from(size).unwrap();
            last.push_str(&" ".repeat(size - last.len()));
        }
        let mut receiver = receiver(&crypto, case);
        let (last, before) = frames.split_last().unwrap();
        for frame in before {
            receiver
                .receive(frame.as_bytes())
                .unwrap_or_else(|e| panic!("{name}: setup frame refused: {e}"));
        }
        let error = receiver.receive(last.as_bytes()).err();
        assert_eq!(
            error.map(|e| e.code().as_str()),
            Some(text(case, "expected_error")),
            "{name}"
        );
    }
}

#[test]
fn the_invalid_cases_cover_what_the_spec_requires() {
    let invalid = fixture("frames-invalid.json");
    let names: BTreeSet<&str> = invalid
        .as_array()
        .unwrap()
        .iter()
        .map(|case| text(case, "name"))
        .collect();
    assert_eq!(names.len(), invalid.as_array().unwrap().len());
    for required in [
        "unknown key in the handshake envelope",
        "unknown key in the sealed envelope",
        "unknown key in the inner frame",
        "unknown key in a body",
        "missing key in the handshake envelope",
        "missing key in the inner frame",
        "duplicate key in the handshake envelope",
        "duplicate key in the sealed envelope",
        "duplicate key in the inner frame",
        "duplicate key in a body",
        "unknown frame type",
        "type in the wrong direction",
        "sealed frame before auth.ok",
        "plain frame after auth.ok",
        "repeated id before auth.ok",
        "unknown key in a turn event",
        "unknown value of a closed list in a body",
        "session type in a plain frame",
        "client.hello in auth mode with a pairing id",
        "client.hello in pair mode without a pairing id",
        "client.hello whose v is not protocol_max",
        "server.hello whose v is not protocol_max",
        "missing key in the sealed envelope",
        "handshake envelope as an array",
        "sealed envelope as an array",
        "inner frame as an array",
        "repeated hello",
        "repeated hello to the client",
        "auth.proof before client.hello",
        "pair.request before client.hello",
        "pair.done before server.hello",
        "auth.confirm before server.hello",
        "bad tag",
        "wrong seq",
        "repeated frame",
        "frame from another connection",
        "reflected frame",
        "handshake frame over 4096 bytes",
        "frame over 4 MiB",
        "history.page with a limit of 0",
        "history.page with a limit of 31",
        "message text over the limit",
    ] {
        assert!(names.contains(required), "missing case: {required}");
    }
    for case in invalid.as_array().unwrap() {
        assert!(
            ErrorCode::from_wire(text(case, "expected_error")).is_some(),
            "{}",
            text(case, "name")
        );
    }
}

#[test]
fn a_handshake_frame_of_exactly_the_limit_is_accepted_and_one_more_byte_is_not() {
    let valid = fixture("frames-valid.json");
    let hello = valid
        .as_array()
        .unwrap()
        .iter()
        .find(|case| text(case, "name") == "client.hello")
        .unwrap();
    let frame = text(hello, "frame");
    let at_limit = format!(
        "{frame}{}",
        " ".repeat(MAX_HANDSHAKE_FRAME_BYTES - frame.len())
    );
    assert!(FrameReceiver::new(Direction::ClientToServer)
        .receive(at_limit.as_bytes())
        .is_ok());
    let over = format!("{at_limit} ");
    assert_eq!(
        code_of(FrameReceiver::new(Direction::ClientToServer).receive(over.as_bytes())),
        "FRAME_TOO_LARGE"
    );
}

#[test]
fn a_sealed_frame_of_exactly_four_mebibytes_is_accepted() {
    let crypto = fixture("crypto-v1.json");
    let (mut sender, mut receiver) = authenticated(&crypto, Direction::ClientToServer);
    let frame = ping(&mut sender, "c3");
    let padded = format!("{frame}{}", " ".repeat(MAX_FRAME_BYTES - frame.len()));
    assert_eq!(padded.len(), MAX_FRAME_BYTES);
    assert!(receiver.receive(padded.as_bytes()).is_ok());
    let (mut sender, mut receiver) = authenticated(&crypto, Direction::ClientToServer);
    let frame = ping(&mut sender, "c3");
    let over = format!("{frame}{}", " ".repeat(MAX_FRAME_BYTES + 1 - frame.len()));
    assert_eq!(
        code_of(receiver.receive(over.as_bytes())),
        "FRAME_TOO_LARGE"
    );
}

#[test]
fn the_crypto_vector_recomputes_from_its_inputs() {
    let c = fixture("crypto-v1.json");
    let p = &c["pairing"];
    let device = pair_of(&p["device_key"]);
    let desktop = pair_of(&p["desktop_key"]);
    assert_eq!(
        device.public_key().to_text(),
        text(&p["device_key"], "public")
    );
    assert_eq!(
        desktop.public_key().to_text(),
        text(&p["desktop_key"], "public")
    );
    let z = device.shared_secret(&desktop.public_key()).unwrap();
    assert_eq!(*z.as_bytes(), bytes32(p, "z"));
    let t_pair = t_pair_of(&c, p);
    assert_eq!(t_pair.to_text(), text(p, "t_pair"));
    let k = pairing_key(&z, &t_pair);
    assert_eq!(*k.as_bytes(), bytes32(p, "k"));
    let pair_secret = Bytes::<32>::from_text(text(&c, "pair_secret")).unwrap();
    assert_eq!(
        pair_secret_proof(&pair_secret, &t_pair).to_text(),
        text(&c, "pair_secret_proof")
    );
    assert_eq!(
        pair_done_proof(&k, &t_pair).to_text(),
        text(&c, "pair_done_proof")
    );
    let (t_auth, k_s2c, k_c2s) = session(&c, "auth_connection", &k);
    let conn = &c["auth_connection"];
    assert_eq!(t_auth.to_text(), text(conn, "t_auth"));
    assert_eq!(*k_s2c.as_bytes(), bytes32(conn, "k_s2c"));
    assert_eq!(*k_c2s.as_bytes(), bytes32(conn, "k_c2s"));
    assert_ne!(k_s2c.as_bytes(), k_c2s.as_bytes());
    assert_eq!(
        device_auth_proof(&k, &t_auth).to_text(),
        text(&c, "device_auth_proof")
    );
    assert_eq!(
        server_auth_proof(&k, &t_auth).to_text(),
        text(&c, "server_auth_proof")
    );
}

#[test]
fn the_json_web_keys_carry_the_scalar_and_the_public_halves() {
    let c = fixture("crypto-v1.json");
    for key in [
        &c["pairing"]["device_key"],
        &c["pairing"]["desktop_key"],
        &c["auth_connection"]["client_eph_key"],
        &c["auth_connection"]["server_eph_key"],
    ] {
        let jwk = &key["jwk"];
        assert_eq!(text(jwk, "kty"), "EC");
        assert_eq!(text(jwk, "crv"), "P-256");
        assert_eq!(text(jwk, "d"), text(key, "scalar"));
        let public = PublicKey::from_text(text(key, "public")).unwrap();
        let raw = public.as_bytes();
        assert_eq!(raw[0], 4);
        assert_eq!(
            Bytes::<32>::from_text(text(jwk, "x")).unwrap().as_bytes(),
            &raw[1..33]
        );
        assert_eq!(
            Bytes::<32>::from_text(text(jwk, "y")).unwrap().as_bytes(),
            &raw[33..65]
        );
    }
}

#[test]
fn the_desktop_derives_its_pairing_key_pair_from_the_install_secret() {
    let c = fixture("crypto-v1.json");
    let p = &c["pairing"];
    let pairing_id = PairingId::from_text(text(p, "pairing_id")).unwrap();
    let scalar = bytes32(&p["desktop_key"], "scalar");
    let derived = desktop_pairing_key_pair::<()>(&pairing_id, |_purpose: &str, _info: &[u8]| {
        Ok(zeroize::Zeroizing::new(scalar))
    });
    assert_eq!(
        derived.unwrap().public_key().to_text(),
        text(&p["desktop_key"], "public")
    );
}

#[test]
fn sealed_entries_reseal_and_open_to_the_same_bytes() {
    let c = fixture("crypto-v1.json");
    for entry in c["sealed_frames"].as_array().unwrap() {
        let direction = direction(entry);
        let mut sender = FrameSender::new(direction);
        sender
            .authenticate(AeadKey::from_bytes(bytes32(
                &c["auth_connection"],
                text(entry, "key"),
            )))
            .unwrap();
        let seq = entry["seq"].as_u64().unwrap();
        let plain: Value = serde_json::from_str(text(entry, "plaintext")).unwrap();
        let mut receiver = FrameReceiver::new(direction);
        receiver
            .authenticate(AeadKey::from_bytes(bytes32(
                &c["auth_connection"],
                text(entry, "key"),
            )))
            .unwrap();
        for _ in 0..seq {
            let skipped = match direction {
                Direction::ClientToServer => sender
                    .send(id("c1"), None, &Body::ProjectsList(EmptyBody {}))
                    .unwrap(),
                Direction::ServerToClient => sender
                    .send(
                        id("s1"),
                        None,
                        &Body::AuthOk(speedwave_remote_protocol::AuthOkBody {
                            level: Level::Full,
                            server_name: "MacBook Kamila".into(),
                        }),
                    )
                    .unwrap(),
            };
            receiver.receive(skipped.as_bytes()).unwrap();
        }
        let received = receiver.receive(text(entry, "frame").as_bytes()).unwrap();
        assert_eq!(received.seq, Some(seq));
        assert_eq!(received.id.as_str(), text(&plain, "id"));
    }
}

#[test]
fn match_device_proof_finds_the_pairing_among_candidates_and_nothing_otherwise() {
    let c = fixture("crypto-v1.json");
    let first = k_of(&c, &c["pairing"]);
    let second = k_of(&c, &c["second_pairing"]["pairing"]);
    let (t_auth, _, _) = session(&c, "auth_connection", &first);
    let proof = digest(&c, "device_auth_proof");
    let second_proof = digest(&c["second_pairing"], "device_auth_proof");
    assert_eq!(
        device_auth_proof(&second, &t_auth).to_text(),
        second_proof.to_text()
    );
    let filler = |n: u8| PairingKey::from_bytes([n; 32]);
    let mut candidates: Vec<PairingKey> = (1..=MAX_PAIRINGS as u8 - 1).map(filler).collect();
    candidates.push(PairingKey::from_bytes(*first.as_bytes()));
    assert_eq!(candidates.len(), MAX_PAIRINGS);
    assert_eq!(
        match_device_proof(&candidates, &t_auth, &proof),
        Some(MAX_PAIRINGS - 1)
    );
    let both = [
        PairingKey::from_bytes(*first.as_bytes()),
        PairingKey::from_bytes(*second.as_bytes()),
    ];
    assert_eq!(match_device_proof(&both, &t_auth, &second_proof), Some(1));
    assert_eq!(match_device_proof(&both[1..], &t_auth, &proof), None);
    assert_eq!(match_device_proof(&[], &t_auth, &proof), None);
}

#[test]
fn another_connection_with_the_same_k_gets_other_keys() {
    let c = fixture("crypto-v1.json");
    let k = k_of(&c, &c["pairing"]);
    let (t_auth, s2c, c2s) = session(&c, "auth_connection", &k);
    let (other_t_auth, other_s2c, other_c2s) = session(&c, "other_connection", &k);
    assert_ne!(t_auth.to_text(), other_t_auth.to_text());
    assert_ne!(s2c.as_bytes(), other_s2c.as_bytes());
    assert_ne!(c2s.as_bytes(), other_c2s.as_bytes());
    assert_eq!(
        *other_s2c.as_bytes(),
        bytes32(&c["other_connection"], "k_s2c")
    );
}

#[test]
fn a_changed_protocol_max_in_either_hello_changes_t_auth_and_voids_the_proof() {
    let c = fixture("crypto-v1.json");
    let k = k_of(&c, &c["pairing"]);
    let conn = &c["auth_connection"];
    let client = text(conn, "client_hello");
    let server = text(conn, "server_hello");
    let t_auth = auth_transcript_hash(client.as_bytes(), server.as_bytes());
    let proof = device_auth_proof(&k, &t_auth);
    let raised_client = client.replacen("\"protocol_max\":1", "\"protocol_max\":2", 1);
    let raised_server = server.replacen("\"protocol_max\":1", "\"protocol_max\":2", 1);
    assert_ne!(raised_client, client);
    assert_ne!(raised_server, server);
    let candidates = [PairingKey::from_bytes(*k.as_bytes())];
    for (changed_client, changed_server) in [
        (raised_client.as_str(), server),
        (client, raised_server.as_str()),
    ] {
        let other = auth_transcript_hash(changed_client.as_bytes(), changed_server.as_bytes());
        assert_ne!(other.to_text(), t_auth.to_text());
        assert_eq!(match_device_proof(&candidates, &other, &proof), None);
    }
    assert_eq!(match_device_proof(&candidates, &t_auth, &proof), Some(0));
}

fn proof_of(body: &Body) -> Digest {
    match body {
        Body::PairDone(b) | Body::AuthProof(b) | Body::AuthConfirm(b) => b.proof,
        other => panic!("not a proof frame: {other:?}"),
    }
}

fn proof_frame(sender: &mut FrameSender, frame_id: &str, re: Option<&str>, body: Body) -> String {
    sender.send(id(frame_id), re.map(id), &body).unwrap()
}

#[test]
fn both_sides_run_the_pairing_and_authentication_on_the_codec() {
    let c = fixture("crypto-v1.json");
    let p = &c["pairing"];
    let pair_secret = Bytes::<32>::from_text(text(&c, "pair_secret")).unwrap();

    let pair = &c["pair_connection"];
    let mut desktop_in = FrameReceiver::new(Direction::ClientToServer);
    let mut device_in = FrameReceiver::new(Direction::ServerToClient);
    let mut device_tx = FrameSender::new(Direction::ClientToServer);
    let mut desktop_tx = FrameSender::new(Direction::ServerToClient);
    let client_hello = desktop_in
        .receive(text(pair, "client_hello").as_bytes())
        .unwrap();
    let server_hello = device_in
        .receive(text(pair, "server_hello").as_bytes())
        .unwrap();
    let pairing_id = PairingId::from_text(text(p, "pairing_id")).unwrap();
    let scalar = bytes32(&p["desktop_key"], "scalar");
    let desktop = desktop_pairing_key_pair::<()>(&pairing_id, |_purpose: &str, _info: &[u8]| {
        Ok(zeroize::Zeroizing::new(scalar))
    })
    .unwrap();
    let device = pair_of(&p["device_key"]);
    let install_id = InstallId::new(text(p, "install_id")).unwrap();
    let device_name = DeviceName::new(text(p, "device_name")).unwrap();
    let device_t_pair = pair_transcript_hash(&PairTranscript {
        pairing_id: &pairing_id,
        install_id: &install_id,
        device_name: &device_name,
        device_kind: DeviceKind::Phone,
        desktop_pub: &desktop.public_key(),
        device_pub: &device.public_key(),
        client_hello_raw: &client_hello.raw,
        server_hello_raw: &server_hello.raw,
    });
    assert_eq!(device_t_pair.to_text(), text(p, "t_pair"));

    let request = proof_frame(
        &mut device_tx,
        "c2",
        None,
        Body::PairRequest(PairRequestBody {
            method: PairMethod::Qr,
            install_id: install_id.clone(),
            device_name: device_name.clone(),
            device_kind: DeviceKind::Phone,
            device_pub: device.public_key(),
            proof: pair_secret_proof(&pair_secret, &device_t_pair),
        }),
    );
    let received = desktop_in.receive(request.as_bytes()).unwrap();
    let request_body = match &received.body {
        Body::PairRequest(b) => b,
        other => panic!("not pair.request: {other:?}"),
    };
    let desktop_t_pair = pair_transcript_hash(&PairTranscript {
        pairing_id: &pairing_id,
        install_id: &request_body.install_id,
        device_name: &request_body.device_name,
        device_kind: request_body.device_kind,
        desktop_pub: &desktop.public_key(),
        device_pub: &request_body.device_pub,
        client_hello_raw: &client_hello.raw,
        server_hello_raw: &server_hello.raw,
    });
    assert_eq!(desktop_t_pair.to_text(), text(p, "t_pair"));
    assert!(proofs_match(
        &pair_secret_proof(&pair_secret, &desktop_t_pair),
        &request_body.proof
    ));
    assert_eq!(
        pair_secret_proof(&pair_secret, &desktop_t_pair).to_text(),
        text(&c, "pair_secret_proof")
    );
    let desktop_k = pairing_key(
        &desktop.shared_secret(&request_body.device_pub).unwrap(),
        &desktop_t_pair,
    );
    assert_eq!(*desktop_k.as_bytes(), bytes32(p, "k"));

    let done = proof_frame(
        &mut desktop_tx,
        "s2",
        Some("c2"),
        Body::PairDone(speedwave_remote_protocol::ProofBody {
            proof: pair_done_proof(&desktop_k, &desktop_t_pair),
        }),
    );
    let received = device_in.receive(done.as_bytes()).unwrap();
    assert_eq!(received.re, Some(id("c2")));
    let device_k = pairing_key(
        &device.shared_secret(&desktop.public_key()).unwrap(),
        &device_t_pair,
    );
    assert_eq!(*device_k.as_bytes(), bytes32(p, "k"));
    assert!(proofs_match(
        &pair_done_proof(&device_k, &device_t_pair),
        &proof_of(&received.body)
    ));
    assert_eq!(
        proof_of(&received.body).to_text(),
        text(&c, "pair_done_proof")
    );

    let second_k = k_of(&c, &c["second_pairing"]["pairing"]);
    let auth = &c["auth_connection"];
    let mut server_in = FrameReceiver::new(Direction::ClientToServer);
    let mut client_in = FrameReceiver::new(Direction::ServerToClient);
    let mut phone_tx = FrameSender::new(Direction::ClientToServer);
    let mut server_tx = FrameSender::new(Direction::ServerToClient);
    let hello_c = server_in
        .receive(text(auth, "client_hello").as_bytes())
        .unwrap();
    let hello_s = client_in
        .receive(text(auth, "server_hello").as_bytes())
        .unwrap();
    let server_t_auth = auth_transcript_hash(&hello_c.raw, text(auth, "server_hello").as_bytes());
    let client_t_auth = auth_transcript_hash(text(auth, "client_hello").as_bytes(), &hello_s.raw);
    assert_eq!(server_t_auth.to_text(), text(auth, "t_auth"));
    assert_eq!(client_t_auth.to_text(), text(auth, "t_auth"));

    let proof_text = proof_frame(
        &mut phone_tx,
        "c2",
        Some("s1"),
        Body::AuthProof(speedwave_remote_protocol::ProofBody {
            proof: device_auth_proof(&device_k, &client_t_auth),
        }),
    );
    let received = server_in.receive(proof_text.as_bytes()).unwrap();
    let candidates = [
        PairingKey::from_bytes(*second_k.as_bytes()),
        PairingKey::from_bytes(*desktop_k.as_bytes()),
    ];
    let matched =
        match_device_proof(&candidates, &server_t_auth, &proof_of(&received.body)).unwrap();
    assert_eq!(matched, 1);
    assert!(proofs_match(
        &device_auth_proof(&candidates[matched], &server_t_auth),
        &proof_of(&received.body)
    ));
    assert_eq!(
        proof_of(&received.body).to_text(),
        text(&c, "device_auth_proof")
    );

    let confirm_text = proof_frame(
        &mut server_tx,
        "s2",
        Some("c2"),
        Body::AuthConfirm(speedwave_remote_protocol::ProofBody {
            proof: server_auth_proof(&candidates[matched], &server_t_auth),
        }),
    );
    let received = client_in.receive(confirm_text.as_bytes()).unwrap();
    assert!(proofs_match(
        &server_auth_proof(&device_k, &client_t_auth),
        &proof_of(&received.body)
    ));
    assert_eq!(
        proof_of(&received.body).to_text(),
        text(&c, "server_auth_proof")
    );

    let eph_of = |body: &Body| match body {
        Body::ClientHello(h) => h.eph_pub,
        Body::ServerHello(h) => h.eph_pub,
        other => panic!("not a hello: {other:?}"),
    };
    let server_z_e = ephemeral(&auth["server_eph_key"])
        .agree(&eph_of(&hello_c.body))
        .unwrap();
    let client_z_e = ephemeral(&auth["client_eph_key"])
        .agree(&eph_of(&hello_s.body))
        .unwrap();
    let server_keys = session_keys(&candidates[matched], &server_z_e, &server_t_auth);
    let client_keys = session_keys(&device_k, &client_z_e, &client_t_auth);
    assert_eq!(
        server_keys.server_to_client.as_bytes(),
        client_keys.server_to_client.as_bytes()
    );
    assert_eq!(
        server_keys.client_to_server.as_bytes(),
        client_keys.client_to_server.as_bytes()
    );
    assert_eq!(
        *server_keys.client_to_server.as_bytes(),
        bytes32(auth, "k_c2s")
    );

    let key_of = |key: &AeadKey| AeadKey::from_bytes(*key.as_bytes());
    for sender in [&mut server_tx, &mut phone_tx] {
        sender.set_version(1);
    }
    for receiver in [&mut client_in, &mut server_in] {
        receiver.set_version(1);
    }
    server_tx
        .authenticate(key_of(&server_keys.server_to_client))
        .unwrap();
    phone_tx
        .authenticate(key_of(&client_keys.client_to_server))
        .unwrap();
    client_in
        .authenticate(key_of(&client_keys.server_to_client))
        .unwrap();
    server_in
        .authenticate(key_of(&server_keys.client_to_server))
        .unwrap();

    let auth_ok = server_tx
        .send(
            id("s3"),
            None,
            &Body::AuthOk(speedwave_remote_protocol::AuthOkBody {
                level: Level::Full,
                server_name: "MacBook Kamila".into(),
            }),
        )
        .unwrap();
    assert_eq!(
        client_in.receive(auth_ok.as_bytes()).unwrap().frame_type(),
        FrameType::AuthOk
    );
    let list = ping(&mut phone_tx, "c3");
    let received = server_in.receive(list.as_bytes()).unwrap();
    assert_eq!(received.seq, Some(0));
    let answer = server_tx
        .send(
            id("s4"),
            Some(id("c3")),
            &Body::Projects(speedwave_remote_protocol::ProjectsBody { projects: vec![] }),
        )
        .unwrap();
    let received = client_in.receive(answer.as_bytes()).unwrap();
    assert_eq!(received.seq, Some(1));
    assert_eq!(received.re, Some(id("c3")));
}

#[test]
fn the_sender_refuses_a_frame_of_the_wrong_direction_or_stage() {
    let c = fixture("crypto-v1.json");
    let list = Body::ProjectsList(EmptyBody {});
    assert_eq!(
        code_of(FrameSender::new(Direction::ClientToServer).send(id("c3"), None, &list)),
        "BAD_FRAME"
    );
    assert_eq!(
        code_of(FrameSender::new(Direction::ServerToClient).send(id("s3"), None, &list)),
        "BAD_FRAME"
    );
    let (mut sealed, _) = authenticated(&c, Direction::ClientToServer);
    let proof = Body::AuthProof(speedwave_remote_protocol::ProofBody {
        proof: digest(&c, "device_auth_proof"),
    });
    assert_eq!(code_of(sealed.send(id("c2"), None, &proof)), "BAD_FRAME");
}

#[test]
fn after_set_version_another_v_is_refused_in_both_stages() {
    let c = fixture("crypto-v1.json");
    let valid = fixture("frames-valid.json");
    let mut handshake = FrameReceiver::new(Direction::ServerToClient);
    handshake
        .receive(frame_of(&valid, "server.hello").as_bytes())
        .unwrap();
    handshake.set_version(2);
    assert_eq!(
        handshake
            .receive(frame_of(&valid, "pair.done").as_bytes())
            .err(),
        Some(FrameError::WrongVersion)
    );
    let (mut sender, mut receiver) = authenticated(&c, Direction::ClientToServer);
    let frame = ping(&mut sender, "c3");
    receiver.set_version(2);
    assert_eq!(
        receiver.receive(frame.as_bytes()).err(),
        Some(FrameError::WrongVersion)
    );
}

#[test]
fn ids_are_not_tracked_after_auth_ok() {
    let c = fixture("crypto-v1.json");
    let (mut sender, mut receiver) = authenticated(&c, Direction::ClientToServer);
    for _ in 0..3 {
        let frame = ping(&mut sender, "c3");
        assert!(receiver.receive(frame.as_bytes()).is_ok());
    }
}

#[test]
fn a_refused_frame_does_not_consume_a_seq() {
    let c = fixture("crypto-v1.json");
    let (mut sender, mut receiver) = authenticated(&c, Direction::ClientToServer);
    let first = ping(&mut sender, "c3");
    let second = ping(&mut sender, "c4");
    assert_eq!(code_of(receiver.receive(second.as_bytes())), "BAD_TAG");
    let garbled = first.replacen("\"ct\":\"", "\"ct\":\"A", 1);
    assert!(receiver.receive(garbled.as_bytes()).is_err());
    assert_eq!(receiver.receive(first.as_bytes()).unwrap().seq, Some(0));
    assert_eq!(receiver.receive(second.as_bytes()).unwrap().seq, Some(1));
}

#[test]
fn a_frame_the_sender_cannot_fit_does_not_consume_a_seq() {
    let c = fixture("crypto-v1.json");
    let (mut sender, mut receiver) = authenticated(&c, Direction::ClientToServer);
    let long = "a".repeat(MAX_FRAME_BYTES);
    let refused = sender.send(
        id("c3"),
        None,
        &Body::MessageSend(speedwave_remote_protocol::MessageSendBody {
            tab_id: speedwave_remote_protocol::TabId::new("0b6f3c2e-7a41-4c1e-9f0a-2d8e5b7c9a11")
                .unwrap(),
            text: long,
        }),
    );
    assert!(refused.is_err());
    let frame = ping(&mut sender, "c4");
    assert_eq!(receiver.receive(frame.as_bytes()).unwrap().seq, Some(0));
}

#[test]
fn the_constants_have_the_values_of_the_protocol() {
    assert_eq!(MAX_FRAME_BYTES, 4 * 1024 * 1024);
    assert_eq!(MAX_HANDSHAKE_FRAME_BYTES, 4096);
    assert_eq!(MAX_PAIRINGS, 10);
    assert_eq!(
        ErrorCode::from_wire("PAIRING_LIMIT_REACHED"),
        Some(ErrorCode::PairingLimitReached)
    );
}

#[test]
fn the_qr_fixture_parses_and_refuses_as_listed() {
    let qr = fixture("qr-v1.json");
    for case in qr["valid"].as_array().unwrap() {
        let parsed = QrPayload::parse(text(case, "text"))
            .unwrap_or_else(|e| panic!("{}: {e:?}", text(case, "name")));
        assert_eq!(
            parsed.to_text(),
            text(case, "text"),
            "{}",
            text(case, "name")
        );
    }
    let invalid = qr["invalid"].as_array().unwrap();
    assert!(invalid.len() >= 10);
    for case in invalid {
        let error = QrPayload::parse(text(case, "text")).unwrap_err();
        assert_eq!(
            format!("{error:?}"),
            text(case, "expected_error"),
            "{}",
            text(case, "name")
        );
    }
}
