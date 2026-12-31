use std::collections::HashSet;
use std::fmt;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use speedwave_secure_channel::{nullable, open, push_lp, seal, AeadKey};

use crate::body::Body;
use crate::codes::{Direction, ErrorCode, FrameType, Stage};
use crate::consts::{MAX_FRAME_BYTES, MAX_HANDSHAKE_FRAME_BYTES, MAX_SEQ, PROTOCOL_CURRENT};
use crate::wire::{is_object_text, FrameId};

const AAD_LABEL: &[u8] = b"speedwave-remote-frame-v1";
const AEAD_TAG_BYTES: usize = 16;
const SEALED_TEXT_PATTERN: &str = "^[A-Za-z0-9_-]{22,}$";

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct HandshakeEnvelope {
    pub(crate) v: u32,
    #[serde(rename = "type")]
    #[schemars(schema_with = "handshake_types")]
    pub(crate) frame_type: FrameType,
    pub(crate) id: FrameId,
    #[serde(deserialize_with = "nullable")]
    pub(crate) re: Option<FrameId>,
    #[schemars(schema_with = "handshake_bodies")]
    pub(crate) body: Box<RawValue>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SealedEnvelope {
    pub(crate) v: u32,
    #[schemars(range(min = 0, max = MAX_SEQ))]
    pub(crate) seq: u64,
    #[schemars(regex(pattern = SEALED_TEXT_PATTERN))]
    pub(crate) ct: String,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InnerFrame {
    #[serde(rename = "type")]
    #[schemars(schema_with = "session_types")]
    pub(crate) frame_type: FrameType,
    pub(crate) id: FrameId,
    #[serde(deserialize_with = "nullable")]
    pub(crate) re: Option<FrameId>,
    #[schemars(schema_with = "session_bodies")]
    pub(crate) body: Box<RawValue>,
}

struct Wire {
    version: u32,
    frame_type: FrameType,
    id: FrameId,
    re: Option<FrameId>,
    seq: Option<u64>,
    body: Box<RawValue>,
}

/// Why a frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// Too large.
    TooLarge,
    /// Malformed.
    Malformed,
    /// Wrong direction.
    WrongDirection,
    /// Wrong stage.
    WrongStage,
    /// Repeated id before authentication.
    DuplicateId,
    /// Wrong version.
    WrongVersion,
    /// Wrong `seq`.
    BadSeq,
    /// Tag does not verify.
    BadTag,
    /// The sender used `MAX_SEQ`.
    SeqExhausted,
}

impl FrameError {
    /// The error code.
    pub fn code(self) -> ErrorCode {
        match self {
            Self::TooLarge => ErrorCode::FrameTooLarge,
            Self::Malformed
            | Self::WrongDirection
            | Self::WrongStage
            | Self::DuplicateId
            | Self::WrongVersion => ErrorCode::BadFrame,
            Self::BadSeq | Self::BadTag => ErrorCode::BadTag,
            Self::SeqExhausted => ErrorCode::Internal,
        }
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLarge => "frame too large",
            Self::Malformed => "malformed frame",
            Self::WrongDirection => "frame type in the wrong direction",
            Self::WrongStage => "frame in the wrong stage",
            Self::DuplicateId => "duplicate frame id",
            Self::WrongVersion => "wrong protocol version",
            Self::BadSeq => "unexpected sequence number",
            Self::BadTag => "frame tag does not verify",
            Self::SeqExhausted => "sequence numbers exhausted",
        };
        f.write_str(text)
    }
}

impl std::error::Error for FrameError {}

/// A checked frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Protocol version.
    pub version: u32,
    /// Frame id.
    pub id: FrameId,
    /// Answered frame id.
    pub re: Option<FrameId>,
    /// Sequence number, only in the session stage.
    pub seq: Option<u64>,
    /// Parsed body.
    pub body: Body,
    /// Exact bytes of the frame on the wire.
    pub raw: Vec<u8>,
}

impl Frame {
    /// The frame type.
    pub fn frame_type(&self) -> FrameType {
        self.body.frame_type()
    }
}

/// Checks incoming frames.
#[derive(Debug)]
pub struct FrameReceiver {
    direction: Direction,
    version: Option<u32>,
    key: Option<AeadKey>,
    next_seq: u64,
    seen_ids: HashSet<FrameId>,
    hello_seen: bool,
}

impl FrameReceiver {
    /// A receiver of frames that travel in `direction`.
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            version: None,
            key: None,
            next_seq: 0,
            seen_ids: HashSet::new(),
            hello_seen: false,
        }
    }

    /// Sets the negotiated version.
    pub fn set_version(&mut self, version: u32) {
        self.version = Some(version);
    }

    /// Starts the session stage. The key moves into the receiver, as it does into a sender.
    pub fn authenticate(&mut self, key: AeadKey) -> Result<(), FrameError> {
        ensure(self.key.is_none(), FrameError::WrongStage)?;
        self.key = Some(key);
        self.seen_ids = HashSet::new();
        Ok(())
    }

    /// Parses and checks one frame.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Frame, FrameError> {
        let stage = stage_of(self.key.as_ref());
        ensure(bytes.len() <= max_bytes(stage), FrameError::TooLarge)?;
        ensure(is_object_text(bytes), FrameError::Malformed)?;
        let wire = match self.key.as_ref() {
            None => read_handshake(bytes),
            Some(key) => self.read_sealed(key, bytes),
        }?;
        ensure(
            wire.frame_type.travels(self.direction),
            FrameError::WrongDirection,
        )?;
        ensure(in_stage(wire.frame_type, stage), FrameError::WrongStage)?;
        ensure(
            stage == Stage::Session || follows_hello_order(self.hello_seen, wire.frame_type),
            FrameError::WrongStage,
        )?;
        let body =
            Body::parse(wire.frame_type, wire.body.get()).map_err(|_| FrameError::Malformed)?;
        ensure(
            self.version_ok(wire.version, hello_max(&body)),
            FrameError::WrongVersion,
        )?;
        ensure(
            stage == Stage::Session || !self.seen_ids.contains(&wire.id),
            FrameError::DuplicateId,
        )?;
        if stage == Stage::Session {
            self.next_seq += 1;
        } else {
            self.seen_ids.insert(wire.id.clone());
            self.hello_seen = self.hello_seen || is_hello(wire.frame_type);
        }
        Ok(Frame {
            version: wire.version,
            id: wire.id,
            re: wire.re,
            seq: wire.seq,
            body,
            raw: bytes.to_vec(),
        })
    }

    fn read_sealed(&self, key: &AeadKey, bytes: &[u8]) -> Result<Wire, FrameError> {
        let envelope = serde_json::from_slice::<SealedEnvelope>(bytes)
            .map_err(|_| refusal_of::<HandshakeEnvelope>(bytes))?;
        ensure(self.version_ok(envelope.v, None), FrameError::WrongVersion)?;
        ensure(envelope.seq == self.next_seq, FrameError::BadSeq)?;
        let sealed = URL_SAFE_NO_PAD
            .decode(&envelope.ct)
            .map_err(|_| FrameError::Malformed)?;
        let plaintext = open(key, envelope.seq, &aad(envelope.v, envelope.seq), &sealed)
            .map_err(|_| FrameError::BadTag)?;
        ensure(is_object_text(&plaintext), FrameError::Malformed)?;
        let inner =
            serde_json::from_slice::<InnerFrame>(&plaintext).map_err(|_| FrameError::Malformed)?;
        Ok(Wire {
            version: envelope.v,
            frame_type: inner.frame_type,
            id: inner.id,
            re: inner.re,
            seq: Some(envelope.seq),
            body: inner.body,
        })
    }

    fn version_ok(&self, version: u32, hello_max: Option<u32>) -> bool {
        match (hello_max, self.version) {
            (Some(max), _) => version == max,
            (None, Some(negotiated)) => version == negotiated,
            (None, None) => version >= 1,
        }
    }
}

/// Builds outgoing frames.
#[derive(Debug)]
pub struct FrameSender {
    direction: Direction,
    version: u32,
    key: Option<AeadKey>,
    next_seq: Option<u64>,
}

impl FrameSender {
    /// A sender of frames that travel in `direction`.
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            version: PROTOCOL_CURRENT,
            key: None,
            next_seq: Some(0),
        }
    }

    /// Sets the negotiated version.
    pub fn set_version(&mut self, version: u32) {
        self.version = version;
    }

    /// Starts the session stage. The key moves into the sender, so one key cannot start two senders:
    ///
    /// ```compile_fail,E0382
    /// use speedwave_remote_protocol::{AeadKey, Direction, FrameSender};
    ///
    /// let key = AeadKey::from_bytes([1u8; 32]);
    /// let mut first = FrameSender::new(Direction::ServerToClient);
    /// let mut second = FrameSender::new(Direction::ServerToClient);
    /// first.authenticate(key).unwrap();
    /// second.authenticate(key).unwrap();
    /// ```
    pub fn authenticate(&mut self, key: AeadKey) -> Result<(), FrameError> {
        ensure(self.key.is_none(), FrameError::WrongStage)?;
        self.key = Some(key);
        Ok(())
    }

    /// Serializes one frame.
    pub fn send(
        &mut self,
        id: FrameId,
        re: Option<FrameId>,
        body: &Body,
    ) -> Result<String, FrameError> {
        let frame_type = body.frame_type();
        let stage = stage_of(self.key.as_ref());
        ensure(
            frame_type.travels(self.direction),
            FrameError::WrongDirection,
        )?;
        ensure(in_stage(frame_type, stage), FrameError::WrongStage)?;
        let body_text = body.to_text().map_err(|_| FrameError::Malformed)?;
        Body::parse(frame_type, &body_text).map_err(|_| FrameError::Malformed)?;
        let version = hello_max(body).unwrap_or(self.version);
        let raw_body = RawValue::from_string(body_text).map_err(|_| FrameError::Malformed)?;
        let text = match self.key.as_ref() {
            None => serde_json::to_string(&HandshakeEnvelope {
                v: version,
                frame_type,
                id,
                re,
                body: raw_body,
            })
            .map_err(|_| FrameError::Malformed),
            Some(key) => self.seal_frame(
                key,
                version,
                &InnerFrame {
                    frame_type,
                    id,
                    re,
                    body: raw_body,
                },
            ),
        }?;
        ensure(text.len() <= max_bytes(stage), FrameError::TooLarge)?;
        if stage == Stage::Session {
            self.next_seq = self
                .next_seq
                .and_then(|seq| seq.checked_add(1))
                .filter(|seq| *seq <= MAX_SEQ);
        }
        Ok(text)
    }

    fn seal_frame(
        &self,
        key: &AeadKey,
        version: u32,
        inner: &InnerFrame,
    ) -> Result<String, FrameError> {
        let seq = self.next_seq.ok_or(FrameError::SeqExhausted)?;
        let plaintext = serde_json::to_string(inner).map_err(|_| FrameError::Malformed)?;
        let envelope = serde_json::to_string(&SealedEnvelope {
            v: version,
            seq,
            ct: String::new(),
        })
        .map_err(|_| FrameError::Malformed)?;
        ensure(
            envelope.len() + sealed_text_len(plaintext.len()) <= MAX_FRAME_BYTES,
            FrameError::TooLarge,
        )?;
        let sealed = seal(key, seq, &aad(version, seq), plaintext.as_bytes())
            .map_err(|_| FrameError::TooLarge)?;
        serde_json::to_string(&SealedEnvelope {
            v: version,
            seq,
            ct: URL_SAFE_NO_PAD.encode(sealed),
        })
        .map_err(|_| FrameError::Malformed)
    }
}

fn stage_of(key: Option<&AeadKey>) -> Stage {
    if key.is_some() {
        Stage::Session
    } else {
        Stage::Handshake
    }
}

fn max_bytes(stage: Stage) -> usize {
    match stage {
        Stage::Handshake => MAX_HANDSHAKE_FRAME_BYTES,
        Stage::Session => MAX_FRAME_BYTES,
    }
}

fn ensure(condition: bool, error: FrameError) -> Result<(), FrameError> {
    if condition {
        Ok(())
    } else {
        Err(error)
    }
}

fn read_handshake(bytes: &[u8]) -> Result<Wire, FrameError> {
    serde_json::from_slice::<HandshakeEnvelope>(bytes)
        .map(|envelope| Wire {
            version: envelope.v,
            frame_type: envelope.frame_type,
            id: envelope.id,
            re: envelope.re,
            seq: None,
            body: envelope.body,
        })
        .map_err(|_| refusal_of::<SealedEnvelope>(bytes))
}

fn refusal_of<Other: DeserializeOwned>(bytes: &[u8]) -> FrameError {
    if serde_json::from_slice::<Other>(bytes).is_ok() {
        FrameError::WrongStage
    } else {
        FrameError::Malformed
    }
}

fn in_stage(frame_type: FrameType, stage: Stage) -> bool {
    frame_type.stage().is_none_or(|own| own == stage)
}

fn follows_hello_order(hello_seen: bool, frame_type: FrameType) -> bool {
    if hello_seen {
        !is_hello(frame_type)
    } else {
        may_open_handshake(frame_type)
    }
}

fn may_open_handshake(frame_type: FrameType) -> bool {
    is_hello(frame_type) || frame_type.stage().is_none()
}

fn is_hello(frame_type: FrameType) -> bool {
    matches!(frame_type, FrameType::ClientHello | FrameType::ServerHello)
}

fn hello_max(body: &Body) -> Option<u32> {
    match body {
        Body::ClientHello(hello) => Some(hello.protocol_max),
        Body::ServerHello(hello) => Some(hello.protocol_max),
        _ => None,
    }
}

fn aad(version: u32, seq: u64) -> Vec<u8> {
    let mut out = AAD_LABEL.to_vec();
    push_lp(&mut out, version.to_string().as_bytes());
    push_lp(&mut out, seq.to_string().as_bytes());
    out
}

fn sealed_text_len(plaintext_len: usize) -> usize {
    ((plaintext_len + AEAD_TAG_BYTES) * 4).div_ceil(3)
}

fn handshake_types(_: &mut SchemaGenerator) -> Schema {
    types_of(Stage::Handshake)
}

fn session_types(_: &mut SchemaGenerator) -> Schema {
    types_of(Stage::Session)
}

fn handshake_bodies(generator: &mut SchemaGenerator) -> Schema {
    bodies_of(generator, Stage::Handshake)
}

fn session_bodies(generator: &mut SchemaGenerator) -> Schema {
    bodies_of(generator, Stage::Session)
}

fn types_of(stage: Stage) -> Schema {
    let names: Vec<&str> = FrameType::ALL
        .iter()
        .filter(|frame_type| in_stage(**frame_type, stage))
        .map(|frame_type| frame_type.as_str())
        .collect();
    json_schema!({ "type": "string", "enum": names })
}

fn bodies_of(generator: &mut SchemaGenerator, stage: Stage) -> Schema {
    let mut bodies: Vec<serde_json::Value> = Vec::new();
    for (frame_type, schema) in Body::schemas(generator) {
        let value = schema.to_value();
        if in_stage(frame_type, stage) && !bodies.contains(&value) {
            bodies.push(value);
        }
    }
    json_schema!({ "anyOf": bodies })
}

#[cfg(test)]
mod tests {
    use crate::body::{ByeBody, EmptyBody};
    use crate::codes::ByeReason;

    use super::*;

    fn id(text: &str) -> FrameId {
        FrameId::new(text).unwrap_or_else(|_| panic!("frame id"))
    }

    fn key(fill: u8) -> AeadKey {
        AeadKey::from_bytes([fill; 32])
    }

    #[test]
    fn the_aad_is_the_label_and_the_decimal_version_and_seq() {
        let mut expected = b"speedwave-remote-frame-v1".to_vec();
        for part in ["1", "42"] {
            expected.extend_from_slice(&u32::try_from(part.len()).unwrap_or(0).to_be_bytes());
            expected.extend_from_slice(part.as_bytes());
        }
        assert_eq!(aad(1, 42), expected);
    }

    #[test]
    fn a_sender_refuses_the_frame_after_max_seq_and_the_frame_at_max_seq_opens() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        sender.next_seq = Some(MAX_SEQ);
        let last = sender
            .send(id("a"), None, &Body::Ok(EmptyBody {}))
            .unwrap_or_else(|_| panic!("frame at MAX_SEQ"));
        assert_eq!(sender.next_seq, None);
        assert_eq!(
            sender.send(id("b"), None, &Body::Ok(EmptyBody {})),
            Err(FrameError::SeqExhausted)
        );
        let mut receiver = FrameReceiver::new(Direction::ServerToClient);
        receiver
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        receiver.next_seq = MAX_SEQ;
        let frame = receiver
            .receive(last.as_bytes())
            .unwrap_or_else(|_| panic!("receive"));
        assert_eq!(frame.seq, Some(MAX_SEQ));
        assert_eq!(
            receiver.receive(last.as_bytes()).err(),
            Some(FrameError::BadSeq)
        );
    }

    fn array_of(text: &str, keys: &[&str]) -> String {
        let object: serde_json::Value =
            serde_json::from_str(text).unwrap_or_else(|_| panic!("object"));
        serde_json::Value::Array(keys.iter().map(|key| object[*key].clone()).collect()).to_string()
    }

    fn bye() -> Body {
        Body::Bye(ByeBody {
            reason: ByeReason::Policy,
        })
    }

    #[test]
    fn a_handshake_envelope_as_an_array_is_refused_although_the_derive_would_read_it() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        let text = sender
            .send(id("a"), None, &bye())
            .unwrap_or_else(|_| panic!("send"));
        let array = array_of(&text, &["v", "type", "id", "re", "body"]);
        assert!(serde_json::from_str::<HandshakeEnvelope>(&array).is_ok());
        let mut receiver = FrameReceiver::new(Direction::ServerToClient);
        assert_eq!(
            receiver.receive(array.as_bytes()),
            Err(FrameError::Malformed)
        );
        assert!(receiver.receive(text.as_bytes()).is_ok());
    }

    #[test]
    fn a_sealed_envelope_as_an_array_is_refused_although_the_derive_would_read_it() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        let text = sender
            .send(id("a"), None, &bye())
            .unwrap_or_else(|_| panic!("send"));
        let array = array_of(&text, &["v", "seq", "ct"]);
        assert!(serde_json::from_str::<SealedEnvelope>(&array).is_ok());
        let mut receiver = FrameReceiver::new(Direction::ServerToClient);
        receiver
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        assert_eq!(
            receiver.receive(array.as_bytes()),
            Err(FrameError::Malformed)
        );
        assert!(receiver.receive(text.as_bytes()).is_ok());
    }

    #[test]
    fn an_inner_frame_as_an_array_is_refused_although_the_derive_would_read_it() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        let text = sender
            .send(id("a"), None, &bye())
            .unwrap_or_else(|_| panic!("send"));
        let envelope: SealedEnvelope =
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("envelope"));
        let sealed = URL_SAFE_NO_PAD
            .decode(&envelope.ct)
            .unwrap_or_else(|_| panic!("base64url"));
        let plaintext = open(&key(1), 0, &aad(1, 0), &sealed).unwrap_or_else(|_| panic!("open"));
        let inner = String::from_utf8(plaintext).unwrap_or_else(|_| panic!("utf-8"));
        let array = array_of(&inner, &["type", "id", "re", "body"]);
        assert!(serde_json::from_str::<InnerFrame>(&array).is_ok());
        let resealed =
            seal(&key(1), 0, &aad(1, 0), array.as_bytes()).unwrap_or_else(|_| panic!("seal"));
        let forged = serde_json::to_string(&SealedEnvelope {
            v: 1,
            seq: 0,
            ct: URL_SAFE_NO_PAD.encode(resealed),
        })
        .unwrap_or_else(|_| panic!("envelope text"));
        let mut receiver = FrameReceiver::new(Direction::ServerToClient);
        receiver
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        assert_eq!(
            receiver.receive(forged.as_bytes()),
            Err(FrameError::Malformed)
        );
        assert!(receiver.receive(text.as_bytes()).is_ok());
    }

    fn proof_frame(direction: Direction, frame_type: FrameType) -> String {
        let proof = crate::body::ProofBody {
            proof: speedwave_secure_channel::Digest::new([0; 32]),
        };
        let body = match frame_type {
            FrameType::AuthProof => Body::AuthProof(proof),
            FrameType::PairDone => Body::PairDone(proof),
            _ => Body::AuthConfirm(proof),
        };
        FrameSender::new(direction)
            .send(id("a"), None, &body)
            .unwrap_or_else(|_| panic!("send"))
    }

    #[test]
    fn a_handshake_frame_before_the_hello_of_its_direction_is_refused() {
        for (direction, frame_type) in [
            (Direction::ClientToServer, FrameType::AuthProof),
            (Direction::ServerToClient, FrameType::PairDone),
            (Direction::ServerToClient, FrameType::AuthConfirm),
        ] {
            let frame = proof_frame(direction, frame_type);
            let mut receiver = FrameReceiver::new(direction);
            assert_eq!(
                receiver.receive(frame.as_bytes()),
                Err(FrameError::WrongStage),
                "{frame_type:?}"
            );
        }
    }

    #[test]
    fn error_and_bye_are_accepted_before_the_hello() {
        for direction in [Direction::ClientToServer, Direction::ServerToClient] {
            let frame = FrameSender::new(direction)
                .send(id("a"), None, &bye())
                .unwrap_or_else(|_| panic!("send"));
            assert!(FrameReceiver::new(direction)
                .receive(frame.as_bytes())
                .is_ok());
        }
    }

    #[test]
    fn an_error_or_a_bye_is_not_a_hello() {
        let direction = Direction::ClientToServer;
        let bye_frame = FrameSender::new(Direction::ClientToServer)
            .send(id("a"), None, &bye())
            .unwrap_or_else(|_| panic!("send"));
        let proof = proof_frame(direction, FrameType::AuthProof);
        let mut receiver = FrameReceiver::new(direction);
        assert!(receiver.receive(bye_frame.as_bytes()).is_ok());
        assert_eq!(
            receiver.receive(proof.as_bytes()),
            Err(FrameError::WrongStage)
        );
    }

    #[test]
    fn the_computed_text_length_is_the_length_of_the_sealed_text() {
        for length in 0..100 {
            let plaintext = vec![b'a'; length];
            let sealed =
                seal(&key(1), 0, &aad(1, 0), &plaintext).unwrap_or_else(|_| panic!("seal"));
            assert_eq!(
                URL_SAFE_NO_PAD.encode(sealed).len(),
                sealed_text_len(length)
            );
        }
    }

    #[test]
    fn a_frame_is_refused_exactly_when_its_sealed_text_would_pass_the_limit() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        let inner = |length: usize| InnerFrame {
            frame_type: FrameType::Ok,
            id: id("a"),
            re: None,
            body: RawValue::from_string(format!("\"{}\"", "a".repeat(length)))
                .unwrap_or_else(|_| panic!("raw body")),
        };
        let accepted = |length: usize| sender.seal_frame(&key(1), 1, &inner(length));
        let (mut low, mut high) = (3_145_000, 3_146_000);
        assert!(accepted(low).is_ok());
        assert_eq!(accepted(high), Err(FrameError::TooLarge));
        while high - low > 1 {
            let middle = (low + high) / 2;
            if accepted(middle).is_ok() {
                low = middle;
            } else {
                high = middle;
            }
        }
        let longest = accepted(low).unwrap_or_else(|_| panic!("accepted"));
        assert!(longest.len() <= MAX_FRAME_BYTES);
        assert!(longest.len() + 4 > MAX_FRAME_BYTES);
        assert_eq!(accepted(high), Err(FrameError::TooLarge));
    }

    #[test]
    fn a_sender_authenticates_once_and_keeps_its_seq() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("first authenticate"));
        assert!(sender.send(id("a"), None, &bye()).is_ok());
        assert_eq!(sender.authenticate(key(1)), Err(FrameError::WrongStage));
        assert_eq!(sender.authenticate(key(2)), Err(FrameError::WrongStage));
        assert_eq!(sender.next_seq, Some(1));
    }

    #[test]
    fn a_receiver_authenticates_once_and_keeps_its_expected_seq() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        let first = sender
            .send(id("a"), None, &bye())
            .unwrap_or_else(|_| panic!("send"));
        let mut receiver = FrameReceiver::new(Direction::ServerToClient);
        receiver
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("first authenticate"));
        assert!(receiver.receive(first.as_bytes()).is_ok());
        assert_eq!(receiver.authenticate(key(1)), Err(FrameError::WrongStage));
        assert_eq!(receiver.next_seq, 1);
        assert_eq!(
            receiver.receive(first.as_bytes()).err(),
            Some(FrameError::BadSeq)
        );
    }

    #[test]
    fn a_refused_send_does_not_use_a_seq() {
        let mut sender = FrameSender::new(Direction::ServerToClient);
        sender
            .authenticate(key(1))
            .unwrap_or_else(|_| panic!("authenticate"));
        assert!(sender.send(id("a"), None, &bye()).is_ok());
        assert_eq!(sender.next_seq, Some(1));
        let from_client = Body::AuthProof(crate::body::ProofBody {
            proof: speedwave_secure_channel::Digest::new([0; 32]),
        });
        assert_eq!(
            sender.send(id("b"), None, &from_client),
            Err(FrameError::WrongDirection)
        );
        assert_eq!(sender.next_seq, Some(1));
    }

    #[test]
    fn error_codes_follow_the_table() {
        assert_eq!(FrameError::TooLarge.code(), ErrorCode::FrameTooLarge);
        assert_eq!(FrameError::BadSeq.code(), ErrorCode::BadTag);
        assert_eq!(FrameError::BadTag.code(), ErrorCode::BadTag);
        for error in [
            FrameError::Malformed,
            FrameError::WrongDirection,
            FrameError::WrongStage,
            FrameError::DuplicateId,
            FrameError::WrongVersion,
        ] {
            assert_eq!(error.code(), ErrorCode::BadFrame);
        }
        assert_eq!(FrameError::SeqExhausted.code(), ErrorCode::Internal);
    }

    #[test]
    fn every_error_has_its_own_message() {
        let errors = [
            FrameError::TooLarge,
            FrameError::Malformed,
            FrameError::WrongDirection,
            FrameError::WrongStage,
            FrameError::DuplicateId,
            FrameError::WrongVersion,
            FrameError::BadSeq,
            FrameError::BadTag,
            FrameError::SeqExhausted,
        ];
        let messages: std::collections::BTreeSet<String> =
            errors.iter().map(ToString::to_string).collect();
        assert_eq!(messages.len(), errors.len());
    }
}
