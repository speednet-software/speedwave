use std::collections::HashSet;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::body::{Body, Digest};
use crate::codes::{Direction, ErrorCode, FrameType};
use crate::consts::PROTOCOL_CURRENT;
use crate::crypto::DirectionKey;
use crate::wire::{nullable, FrameId, SessionId};

const MAC_LABEL: &[u8] = b"speedwave-browser-frame-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope {
    pub(crate) v: u32,
    #[serde(rename = "type")]
    pub(crate) frame_type: FrameType,
    pub(crate) id: FrameId,
    #[serde(deserialize_with = "nullable")]
    pub(crate) re: Option<FrameId>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) seq: Option<u64>,
    #[serde(deserialize_with = "nullable")]
    pub(crate) session: Option<SessionId>,
    pub(crate) body: String,
    #[serde(deserialize_with = "nullable")]
    pub(crate) mac: Option<Digest>,
}

/// Why a frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The frame exceeds the limit of its direction.
    TooLarge,
    /// The envelope or the body does not match the protocol.
    Malformed,
    /// The frame type does not travel in this direction.
    WrongDirection,
    /// The sender already used this id before authentication.
    DuplicateId,
    /// `v` is not the negotiated version, or not `protocol_max` in a hello.
    WrongVersion,
    /// `seq` is not the expected counter value, or set before authentication.
    BadSeq,
    /// The MAC does not verify, is missing after authentication or present before it.
    BadMac,
}

impl FrameError {
    /// The protocol error code of this failure.
    pub fn code(self) -> ErrorCode {
        match self {
            Self::TooLarge => ErrorCode::FrameTooLarge,
            Self::Malformed | Self::WrongDirection | Self::DuplicateId | Self::WrongVersion => {
                ErrorCode::BadFrame
            }
            Self::BadSeq | Self::BadMac => ErrorCode::BadMac,
        }
    }
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLarge => "frame too large",
            Self::Malformed => "malformed frame",
            Self::WrongDirection => "frame type in the wrong direction",
            Self::DuplicateId => "duplicate frame id",
            Self::WrongVersion => "wrong protocol version",
            Self::BadSeq => "unexpected sequence number",
            Self::BadMac => "frame MAC does not verify",
        };
        f.write_str(text)
    }
}

impl std::error::Error for FrameError {}

/// A received frame that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Protocol version of the frame.
    pub version: u32,
    /// Frame id.
    pub id: FrameId,
    /// Id of the frame this one answers.
    pub re: Option<FrameId>,
    /// Sequence number, set from `auth.ok` on.
    pub seq: Option<u64>,
    /// Session id.
    pub session: Option<SessionId>,
    /// Parsed body.
    pub body: Body,
    body_text: String,
}

impl Frame {
    /// The frame type.
    pub fn frame_type(&self) -> FrameType {
        self.body.frame_type()
    }

    /// The bytes the frame MAC covers; the hellos' values feed `T_auth`.
    pub fn mac_input(&self) -> Vec<u8> {
        mac_input(
            self.version,
            self.frame_type(),
            &self.id,
            self.re.as_ref(),
            self.seq,
            self.session.as_ref(),
            &self.body_text,
        )
    }
}

/// Checks incoming frames of one direction of one connection.
#[derive(Debug)]
pub struct FrameReceiver {
    direction: Direction,
    version: Option<u32>,
    key: Option<DirectionKey>,
    next_seq: u64,
    seen_ids: HashSet<FrameId>,
}

impl FrameReceiver {
    /// A receiver for frames travelling in `direction`.
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            version: None,
            key: None,
            next_seq: 0,
            seen_ids: HashSet::new(),
        }
    }

    /// Requires `version` in every later frame except the hellos.
    pub fn set_version(&mut self, version: u32) {
        self.version = Some(version);
    }

    /// Requires a MAC under `key` and a counter from 0 in every later frame.
    pub fn authenticate(&mut self, key: DirectionKey) {
        self.key = Some(key);
        self.next_seq = 0;
        self.seen_ids = HashSet::new();
    }

    /// Parses and checks one frame.
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Frame, FrameError> {
        if bytes.len() > self.direction.max_frame_bytes() {
            return Err(FrameError::TooLarge);
        }
        let envelope: Envelope =
            serde_json::from_slice(bytes).map_err(|_| FrameError::Malformed)?;
        if !envelope.frame_type.travels(self.direction) {
            return Err(FrameError::WrongDirection);
        }
        self.check_mac(&envelope)?;
        let body =
            Body::parse(envelope.frame_type, &envelope.body).map_err(|_| FrameError::Malformed)?;
        if !body.is_consistent() {
            return Err(FrameError::Malformed);
        }
        let version_ok = match (body.hello_range(), self.version) {
            (Some((_, max)), _) => envelope.v == max,
            (None, Some(version)) => envelope.v == version,
            (None, None) => envelope.v >= 1,
        };
        if !version_ok {
            return Err(FrameError::WrongVersion);
        }
        if self.key.is_some() {
            self.next_seq += 1;
        } else if !self.seen_ids.insert(envelope.id.clone()) {
            return Err(FrameError::DuplicateId);
        }
        Ok(Frame {
            version: envelope.v,
            id: envelope.id,
            re: envelope.re,
            seq: envelope.seq,
            session: envelope.session,
            body,
            body_text: envelope.body,
        })
    }

    fn check_mac(&self, envelope: &Envelope) -> Result<(), FrameError> {
        let Some(key) = &self.key else {
            if envelope.seq.is_some() {
                return Err(FrameError::BadSeq);
            }
            if envelope.mac.is_some() || envelope.frame_type == FrameType::AuthOk {
                return Err(FrameError::BadMac);
            }
            return Ok(());
        };
        if envelope.seq != Some(self.next_seq) {
            return Err(FrameError::BadSeq);
        }
        let Some(mac) = &envelope.mac else {
            return Err(FrameError::BadMac);
        };
        let input = mac_input(
            envelope.v,
            envelope.frame_type,
            &envelope.id,
            envelope.re.as_ref(),
            envelope.seq,
            envelope.session.as_ref(),
            &envelope.body,
        );
        if key.verifies(&input, mac.as_bytes()) {
            Ok(())
        } else {
            Err(FrameError::BadMac)
        }
    }
}

/// Builds outgoing frames of one direction of one connection.
#[derive(Debug)]
pub struct FrameSender {
    direction: Direction,
    version: u32,
    key: Option<DirectionKey>,
    next_seq: u64,
}

impl FrameSender {
    /// A sender for frames travelling in `direction`, at the current protocol version.
    pub fn new(direction: Direction) -> Self {
        Self {
            direction,
            version: PROTOCOL_CURRENT,
            key: None,
            next_seq: 0,
        }
    }

    /// Writes `version` into every later frame except the hellos.
    pub fn set_version(&mut self, version: u32) {
        self.version = version;
    }

    /// MACs every later frame under `key` with a counter from 0.
    pub fn authenticate(&mut self, key: DirectionKey) {
        self.key = Some(key);
        self.next_seq = 0;
    }

    /// Serializes one frame.
    pub fn send(
        &mut self,
        id: FrameId,
        re: Option<FrameId>,
        session: Option<SessionId>,
        body: &Body,
    ) -> Result<String, FrameError> {
        let frame_type = body.frame_type();
        if !frame_type.travels(self.direction) {
            return Err(FrameError::WrongDirection);
        }
        if !body.is_consistent() {
            return Err(FrameError::Malformed);
        }
        let v = body.hello_range().map_or(self.version, |(_, max)| max);
        let body_text = body.to_text().map_err(|_| FrameError::Malformed)?;
        let (seq, mac) = match &self.key {
            Some(key) => {
                let seq = Some(self.next_seq);
                let input = mac_input(
                    v,
                    frame_type,
                    &id,
                    re.as_ref(),
                    seq,
                    session.as_ref(),
                    &body_text,
                );
                (seq, Some(Digest::new(key.mac(&input))))
            }
            None => (None, None),
        };
        let envelope = Envelope {
            v,
            frame_type,
            id,
            re,
            seq,
            session,
            body: body_text,
            mac,
        };
        let text = serde_json::to_string(&envelope).map_err(|_| FrameError::Malformed)?;
        if text.len() > self.direction.max_frame_bytes() {
            return Err(FrameError::TooLarge);
        }
        if self.key.is_some() {
            self.next_seq += 1;
        }
        Ok(text)
    }
}

pub(crate) fn push_lp(out: &mut Vec<u8>, bytes: &[u8]) {
    let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(bytes);
}

fn mac_input(
    v: u32,
    frame_type: FrameType,
    id: &FrameId,
    re: Option<&FrameId>,
    seq: Option<u64>,
    session: Option<&SessionId>,
    body: &str,
) -> Vec<u8> {
    let mut out = MAC_LABEL.to_vec();
    push_lp(&mut out, v.to_string().as_bytes());
    push_lp(&mut out, frame_type.as_str().as_bytes());
    push_lp(&mut out, id.as_str().as_bytes());
    push_lp(&mut out, re.map_or("", FrameId::as_str).as_bytes());
    push_lp(
        &mut out,
        seq.map(|s| s.to_string()).unwrap_or_default().as_bytes(),
    );
    push_lp(&mut out, session.map_or("", SessionId::as_str).as_bytes());
    push_lp(&mut out, body.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_is_a_big_endian_length_then_the_bytes() {
        let mut out = Vec::new();
        push_lp(&mut out, b"ab");
        push_lp(&mut out, b"");
        assert_eq!(out, [0, 0, 0, 2, b'a', b'b', 0, 0, 0, 0]);
    }

    #[test]
    fn mac_input_writes_absent_values_as_empty_strings() {
        let id = FrameId::new("a1").unwrap_or_else(|_| panic!("id"));
        let input = mac_input(1, FrameType::AuthOk, &id, None, Some(0), None, "{}");
        let mut expected = MAC_LABEL.to_vec();
        for part in ["1", "auth.ok", "a1", "", "0", "", "{}"] {
            push_lp(&mut expected, part.as_bytes());
        }
        assert_eq!(input, expected);
    }
}
