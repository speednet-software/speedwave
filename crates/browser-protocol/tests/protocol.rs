//! Protocol tests over the fixtures.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;

use serde_json::Value;
use speedwave_browser_protocol::{
    auth_transcript_hash, commitment, denied, desktop_auth_proof, extension_auth_proof,
    pair_done_proof, pair_transcript_hash, pairing_code, pairing_key, proofs_match, session_keys,
    verify_commitment, ActionEffect, ActionOutput, Body, Bytes, ClosedTabOutput, ConsentMode,
    Direction, DirectionKey, EcdhKeyPair, ErrorBody, ErrorCode, EventBody, EventKind, ExtensionId,
    FrameId, FrameReceiver, FrameSender, FrameType, InstallId, JpegImage, Level, LinkRef,
    ListTabsOutput, Nonce, Op, OpCallBody, OpCancelBody, OpOutput, OpResultBody, Origin, PageUrl,
    PairTranscript, PairingId, PrepareId, PublicKey, ReadPageOutput, ScreenshotOutput,
    ScrollDirection, SessionCloseBody, SessionCloseReason, SessionId, SessionOpenBody,
    SessionPagesBody, SessionPolicyBody, Site, SitesMode, SitesPolicy, SkipReason, SkippedFrame,
    TabInfo, TabOutput, TabRef, WaitOutput, FIXED_DENYLIST, MAX_PAGE_TEXT_CHARS, MAX_SITE_RULES,
    MAX_SKIPPED_FRAMES,
};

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

fn direction(value: &Value) -> Direction {
    match text(value, "direction") {
        "desktop_to_extension" => Direction::DesktopToExtension,
        "extension_to_desktop" => Direction::ExtensionToDesktop,
        other => panic!("unknown direction {other}"),
    }
}

fn key(crypto: &Value, case: &Value) -> Option<DirectionKey> {
    case["key"]
        .as_str()
        .map(|name| DirectionKey::from_bytes(bytes32(crypto, name)))
}

fn receiver(crypto: &Value, case: &Value) -> FrameReceiver {
    let mut receiver = FrameReceiver::new(direction(case));
    if let Some(key) = key(crypto, case) {
        receiver.authenticate(key);
    }
    receiver
}

#[test]
fn every_valid_frame_is_accepted_and_rebuilt_byte_for_byte() {
    let crypto = fixture("crypto-v1.json");
    let valid = fixture("frames-valid.json");
    let mut types_seen = std::collections::BTreeSet::new();
    for case in valid.as_array().unwrap() {
        let name = text(case, "name");
        let frame_text = text(case, "frame");
        let frame = receiver(&crypto, case)
            .receive(frame_text.as_bytes())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        types_seen.insert(frame.frame_type());
        let mut sender = FrameSender::new(direction(case));
        if let Some(key) = key(&crypto, case) {
            sender.authenticate(key);
        }
        let rebuilt = sender
            .send(
                frame.id.clone(),
                frame.re.clone(),
                frame.session.clone(),
                &frame.body,
            )
            .unwrap();
        assert_eq!(rebuilt, frame_text, "{name}");
    }
    assert_eq!(types_seen.len(), FrameType::ALL.len());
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
fn a_frame_one_byte_under_the_limit_is_not_refused_for_size() {
    let frame = FrameSender::new(Direction::DesktopToExtension)
        .send(
            FrameId::new("a").unwrap(),
            None,
            None,
            &Body::Error(ErrorBody {
                code: ErrorCode::Internal,
            }),
        )
        .unwrap();
    let padded = format!(
        "{frame}{}",
        " ".repeat(speedwave_browser_protocol::MAX_FRAME_TO_EXTENSION - frame.len())
    );
    assert!(FrameReceiver::new(Direction::DesktopToExtension)
        .receive(padded.as_bytes())
        .is_ok());
}

#[test]
fn the_crypto_vector_recomputes_from_its_inputs() {
    let c = fixture("crypto-v1.json");
    let ext = EcdhKeyPair::from_scalar(&bytes32(&c["ext_key"], "scalar")).unwrap();
    let desktop = EcdhKeyPair::from_scalar(&bytes32(&c["desktop_key"], "scalar")).unwrap();
    assert_eq!(ext.public_key().to_text(), text(&c["ext_key"], "public"));
    assert_eq!(
        desktop.public_key().to_text(),
        text(&c["desktop_key"], "public")
    );
    let ext_nonce = Nonce::from_text(text(&c, "ext_nonce")).unwrap();
    assert_eq!(
        commitment(&ext.public_key(), &ext_nonce).to_text(),
        text(&c, "commitment")
    );
    let z = ext.shared_secret(&desktop.public_key()).unwrap();
    assert_eq!(Nonce::new(*z.as_bytes()).to_text(), text(&c, "z"));
    let pairing_id = PairingId::from_text(text(&c, "pairing_id")).unwrap();
    let install_id = InstallId::new(text(&c, "ext_install_id")).unwrap();
    let t_pair = pair_transcript_hash(&PairTranscript {
        pairing_id: &pairing_id,
        ext_install_id: &install_id,
        origin: text(&c, "origin"),
        desktop_nonce: &Nonce::from_text(text(&c, "desktop_nonce")).unwrap(),
        ext_pub: &ext.public_key(),
        ext_nonce: &ext_nonce,
        desktop_pub: &desktop.public_key(),
        pair_nonce: &Nonce::from_text(text(&c, "pair_nonce")).unwrap(),
    });
    assert_eq!(t_pair.to_text(), text(&c, "t_pair"));
    let k = pairing_key(&z, &t_pair);
    assert_eq!(Nonce::new(*k.as_bytes()).to_text(), text(&c, "k"));
    assert_eq!(pairing_code(&t_pair), text(&c, "code"));
    assert_eq!(
        pair_done_proof(&k, &t_pair).to_text(),
        text(&c, "pair_done_proof")
    );

    let mut ext_side = FrameReceiver::new(Direction::DesktopToExtension);
    let mut desktop_side = FrameReceiver::new(Direction::ExtensionToDesktop);
    let inputs = [
        ext_side
            .receive(text(&c, "desktop_hello_frame").as_bytes())
            .unwrap()
            .mac_input(),
        desktop_side
            .receive(text(&c, "ext_hello_frame").as_bytes())
            .unwrap()
            .mac_input(),
        desktop_side
            .receive(text(&c, "auth_hello_frame").as_bytes())
            .unwrap()
            .mac_input(),
    ];
    let t_auth = auth_transcript_hash(&inputs[0], &inputs[1], &inputs[2]);
    assert_eq!(t_auth.to_text(), text(&c, "t_auth"));
    assert_eq!(
        desktop_auth_proof(&k, &t_auth).to_text(),
        text(&c, "desktop_auth_proof")
    );
    assert_eq!(
        extension_auth_proof(&k, &t_auth).to_text(),
        text(&c, "extension_auth_proof")
    );
    let keys = session_keys(&k, &t_auth);
    assert_eq!(
        Nonce::new(*keys.desktop_to_extension.as_bytes()).to_text(),
        text(&c, "k_d2e")
    );
    assert_eq!(
        Nonce::new(*keys.extension_to_desktop.as_bytes()).to_text(),
        text(&c, "k_e2d")
    );
    ext_side.authenticate(keys.desktop_to_extension);
    let auth_ok = ext_side
        .receive(text(&c["mac_frame"], "frame").as_bytes())
        .unwrap();
    assert_eq!(auth_ok.frame_type(), FrameType::AuthOk);
}

#[test]
fn the_jwk_coordinates_are_the_public_key_halves() {
    let c = fixture("crypto-v1.json");
    for side in ["ext_key", "desktop_key"] {
        let key = &c[side];
        let public = PublicKey::from_text(text(key, "public")).unwrap();
        let x = Bytes::<32>::from_text(text(&key["jwk"], "x")).unwrap();
        let y = Bytes::<32>::from_text(text(&key["jwk"], "y")).unwrap();
        assert_eq!(&public.as_bytes()[1..33], x.as_bytes());
        assert_eq!(&public.as_bytes()[33..], y.as_bytes());
        assert_eq!(text(&key["jwk"], "d"), text(key, "scalar"));
    }
}

#[test]
fn a_commitment_to_other_values_does_not_verify() {
    let c = fixture("crypto-v1.json");
    let committed = Nonce::from_text(text(&c, "commitment")).unwrap();
    let ext_pub = PublicKey::from_text(text(&c["ext_key"], "public")).unwrap();
    let ext_nonce = Nonce::from_text(text(&c, "ext_nonce")).unwrap();
    assert!(verify_commitment(&committed, &ext_pub, &ext_nonce));
    let attacker = EcdhKeyPair::from_scalar(&[0x42; 32]).unwrap().public_key();
    assert!(!verify_commitment(&committed, &attacker, &ext_nonce));
    assert!(!verify_commitment(
        &committed,
        &ext_pub,
        &Nonce::new([0u8; 32])
    ));
}

#[test]
fn a_full_handshake_authenticates_both_directions() {
    let ext = EcdhKeyPair::from_scalar(&[0x11; 32]).unwrap();
    let desktop = EcdhKeyPair::from_scalar(&[0x22; 32]).unwrap();
    let k_ext = pairing_key(
        &ext.shared_secret(&desktop.public_key()).unwrap(),
        &Nonce::new([3; 32]),
    );
    let k_desktop = pairing_key(
        &desktop.shared_secret(&ext.public_key()).unwrap(),
        &Nonce::new([3; 32]),
    );
    let t_auth = auth_transcript_hash(b"d", b"e", b"a");
    assert!(proofs_match(
        &desktop_auth_proof(&k_ext, &t_auth),
        &desktop_auth_proof(&k_desktop, &t_auth)
    ));
    let desktop_keys = session_keys(&k_desktop, &t_auth);
    let ext_keys = session_keys(&k_ext, &t_auth);

    let mut desktop_out = FrameSender::new(Direction::DesktopToExtension);
    desktop_out.authenticate(desktop_keys.desktop_to_extension);
    let mut ext_in = FrameReceiver::new(Direction::DesktopToExtension);
    ext_in.authenticate(ext_keys.desktop_to_extension);
    ext_in.set_version(1);
    for (i, frame_type) in [FrameType::AuthOk, FrameType::OpCall]
        .into_iter()
        .enumerate()
    {
        let body = match frame_type {
            FrameType::AuthOk => Body::AuthOk(speedwave_browser_protocol::EmptyBody {}),
            _ => Body::OpCall(OpCallBody {
                op: Op::ReadPage,
                tab: Some(TabRef::new("t9").unwrap()),
                cursor: None,
                link: None,
                url: None,
                direction: None,
                new_site: false,
                coordinate: None,
                region: None,
            }),
        };
        let text = desktop_out
            .send(
                FrameId::new(format!("d{i}")).unwrap(),
                None,
                Some(SessionId::new("s").unwrap()),
                &body,
            )
            .unwrap();
        let frame = ext_in.receive(text.as_bytes()).unwrap();
        assert_eq!(frame.seq, Some(u64::try_from(i).unwrap()));
        assert_eq!(frame.body, body);
    }

    let mut ext_out = FrameSender::new(Direction::ExtensionToDesktop);
    ext_out.authenticate(ext_keys.extension_to_desktop);
    let mut desktop_in = FrameReceiver::new(Direction::ExtensionToDesktop);
    desktop_in.authenticate(desktop_keys.extension_to_desktop);
    let reply = ext_out
        .send(
            FrameId::new("e0").unwrap(),
            Some(FrameId::new("d1").unwrap()),
            None,
            &Body::Error(ErrorBody {
                code: ErrorCode::TabNotInSession,
            }),
        )
        .unwrap();
    assert!(desktop_in.receive(reply.as_bytes()).is_ok());
    assert_eq!(
        desktop_in.receive(reply.as_bytes()).err().map(|e| e.code()),
        Some(ErrorCode::BadMac)
    );
}

#[test]
fn the_sender_refuses_what_the_receiver_would_refuse() {
    let mut desktop_out = FrameSender::new(Direction::DesktopToExtension);
    let wrong_way = desktop_out.send(
        FrameId::new("a").unwrap(),
        None,
        None,
        &Body::SessionRequest(speedwave_browser_protocol::SessionRequestBody {
            project_label: "demo".into(),
        }),
    );
    assert_eq!(wrong_way.err().map(|e| e.code()), Some(ErrorCode::BadFrame));
    let inconsistent = desktop_out.send(
        FrameId::new("b").unwrap(),
        None,
        None,
        &Body::OpCall(OpCallBody {
            op: Op::ListTabs,
            tab: Some(TabRef::new("t").unwrap()),
            cursor: None,
            link: None,
            url: None,
            direction: None,
            new_site: false,
            coordinate: None,
            region: None,
        }),
    );
    assert_eq!(
        inconsistent.err().map(|e| e.code()),
        Some(ErrorCode::BadFrame)
    );
}

#[test]
fn every_act_frame_names_its_session_and_no_stage_one_frame_has_to() {
    let cancel = Body::OpCancel(OpCancelBody {
        prepare_id: PrepareId::new("p1").unwrap(),
    });
    let mut out = FrameSender::new(Direction::DesktopToExtension);
    let without = out.send(FrameId::new("a").unwrap(), None, None, &cancel);
    assert_eq!(without.err().map(|e| e.code()), Some(ErrorCode::BadFrame));
    let with = out
        .send(
            FrameId::new("b").unwrap(),
            None,
            Some(SessionId::new("s1").unwrap()),
            &cancel,
        )
        .unwrap();
    let mut receiver = FrameReceiver::new(Direction::DesktopToExtension);
    assert!(receiver.receive(with.as_bytes()).is_ok());
    let stripped = with.replacen("\"session\":\"s1\"", "\"session\":null", 1);
    assert_eq!(
        receiver
            .receive(
                stripped
                    .replacen("\"id\":\"b\"", "\"id\":\"c\"", 1)
                    .as_bytes()
            )
            .err()
            .map(|e| e.code()),
        Some(ErrorCode::BadFrame)
    );
    let close = Body::SessionClose(SessionCloseBody {
        reason: SessionCloseReason::Closed,
    });
    assert!(out
        .send(FrameId::new("d").unwrap(), None, None, &close)
        .is_ok());
}

#[test]
fn an_event_about_a_consent_or_an_action_names_only_its_tab() {
    for kind in [EventKind::ConsentPending, EventKind::ActionStarted] {
        let event = |tab: Option<TabRef>, origin: Option<Origin>, blocker: Option<ExtensionId>| {
            Body::Event(EventBody {
                kind,
                tab,
                origin,
                title: None,
                blocker,
            })
        };
        let blocker = ExtensionId::new("a".repeat(32)).unwrap();
        assert!(accepted(
            &event(Some(tab()), None, None),
            Direction::ExtensionToDesktop
        ));
        for refused in [
            event(None, None, None),
            event(Some(tab()), Some(origin()), None),
            event(Some(tab()), None, Some(blocker)),
        ] {
            assert!(!accepted(&refused, Direction::ExtensionToDesktop), "{kind}");
        }
    }
}

#[test]
fn a_title_counts_characters_and_stops_at_512() {
    let listed = |title: String| {
        Body::OpResult(OpResultBody {
            result: Some(OpOutput::ListTabs(ListTabsOutput {
                tabs: vec![TabInfo {
                    tab: TabRef::new("t1").unwrap(),
                    title,
                    origin: Origin::new("https://example.com").unwrap(),
                }],
            })),
            error: None,
        })
    };
    let added = |title: String| {
        Body::Event(EventBody {
            kind: EventKind::TabAdded,
            tab: Some(TabRef::new("t1").unwrap()),
            origin: Some(Origin::new("https://example.com").unwrap()),
            title: Some(title),
            blocker: None,
        })
    };
    let mut out = FrameSender::new(Direction::ExtensionToDesktop);
    let mut desktop_in = FrameReceiver::new(Direction::ExtensionToDesktop);
    for (i, body) in [listed("ł".repeat(512)), added("😀".repeat(512))]
        .into_iter()
        .enumerate()
    {
        let text = out
            .send(FrameId::new(format!("a{i}")).unwrap(), None, None, &body)
            .unwrap();
        assert_eq!(desktop_in.receive(text.as_bytes()).unwrap().body, body);
    }
    for (i, body) in [listed("ł".repeat(513)), added("a".repeat(513))]
        .into_iter()
        .enumerate()
    {
        let refused = out.send(FrameId::new(format!("b{i}")).unwrap(), None, None, &body);
        assert_eq!(refused.err().map(|e| e.code()), Some(ErrorCode::BadFrame));
    }
}

#[test]
fn after_version_negotiation_another_v_is_refused() {
    let text = FrameSender::new(Direction::ExtensionToDesktop)
        .send(
            FrameId::new("a").unwrap(),
            None,
            None,
            &Body::Error(ErrorBody {
                code: ErrorCode::Internal,
            }),
        )
        .unwrap()
        .replacen("{\"v\":1,", "{\"v\":3,", 1);
    let mut receiver = FrameReceiver::new(Direction::ExtensionToDesktop);
    receiver.set_version(1);
    assert_eq!(
        receiver.receive(text.as_bytes()).err().map(|e| e.code()),
        Some(ErrorCode::BadFrame)
    );
}

#[test]
fn after_authentication_the_counter_not_the_id_rules_out_a_replay() {
    let key = || DirectionKey::from_bytes([7; 32]);
    let mut out = FrameSender::new(Direction::ExtensionToDesktop);
    let mut inbound = FrameReceiver::new(Direction::ExtensionToDesktop);
    let bye = Body::Bye(speedwave_browser_protocol::ByeBody {
        reason: speedwave_browser_protocol::ByeReason::Shutdown,
    });
    let plain = out
        .send(FrameId::new("x").unwrap(), None, None, &bye)
        .unwrap();
    inbound.receive(plain.as_bytes()).unwrap();
    assert_eq!(
        inbound.receive(plain.as_bytes()).err().map(|e| e.code()),
        Some(ErrorCode::BadFrame)
    );

    out.authenticate(key());
    inbound.authenticate(key());
    let first = out
        .send(FrameId::new("x").unwrap(), None, None, &bye)
        .unwrap();
    let second = out
        .send(FrameId::new("x").unwrap(), None, None, &bye)
        .unwrap();
    assert_eq!(inbound.receive(first.as_bytes()).unwrap().seq, Some(0));
    assert_eq!(inbound.receive(second.as_bytes()).unwrap().seq, Some(1));
    assert_eq!(
        inbound.receive(second.as_bytes()).err().map(|e| e.code()),
        Some(ErrorCode::BadMac)
    );
}

fn tab() -> TabRef {
    TabRef::new("t1").unwrap()
}

fn origin() -> Origin {
    Origin::new("https://example.com").unwrap()
}

fn accepted(body: &Body, direction: Direction) -> bool {
    FrameSender::new(direction)
        .send(FrameId::new("a").unwrap(), None, None, body)
        .is_ok()
}

#[test]
fn a_cursor_travels_only_with_read_page() {
    let call = |op, tab: Option<TabRef>, cursor| {
        Body::OpCall(OpCallBody {
            op,
            tab,
            cursor,
            link: None,
            url: None,
            direction: None,
            new_site: false,
            coordinate: None,
            region: None,
        })
    };
    let to_ext = Direction::DesktopToExtension;
    assert!(accepted(
        &call(Op::ReadPage, Some(tab()), Some(48_000)),
        to_ext
    ));
    assert!(accepted(&call(Op::ReadPage, Some(tab()), None), to_ext));
    assert!(accepted(&call(Op::Screenshot, Some(tab()), None), to_ext));
    assert!(!accepted(
        &call(Op::Screenshot, Some(tab()), Some(0)),
        to_ext
    ));
    assert!(!accepted(&call(Op::Screenshot, None, None), to_ext));
    assert!(!accepted(&call(Op::ListTabs, None, Some(0)), to_ext));
    assert!(!accepted(&call(Op::ReadPage, None, Some(0)), to_ext));
}

fn page(text: String, skipped: usize) -> Body {
    Body::OpResult(OpResultBody {
        result: Some(OpOutput::ReadPage(ReadPageOutput {
            tab: tab(),
            origin: origin(),
            text,
            cursor: Some(1),
            skipped_frames: vec![
                SkippedFrame {
                    origin: None,
                    reason: SkipReason::Unavailable,
                };
                skipped
            ],
            frame_origins: Vec::new(),
        })),
        error: None,
    })
}

#[test]
fn page_text_counts_characters_and_stops_at_the_limit() {
    let to_desktop = Direction::ExtensionToDesktop;
    assert_eq!(MAX_PAGE_TEXT_CHARS, 48_000);
    assert!(accepted(
        &page("ż".repeat(MAX_PAGE_TEXT_CHARS), 0),
        to_desktop
    ));
    assert!(accepted(
        &page("😀".repeat(MAX_PAGE_TEXT_CHARS), 0),
        to_desktop
    ));
    assert!(!accepted(
        &page("a".repeat(MAX_PAGE_TEXT_CHARS + 1), 0),
        to_desktop
    ));
}

#[test]
fn skipped_frames_stop_at_the_limit() {
    let to_desktop = Direction::ExtensionToDesktop;
    assert_eq!(MAX_SKIPPED_FRAMES, 64);
    assert!(accepted(
        &page(String::new(), MAX_SKIPPED_FRAMES),
        to_desktop
    ));
    assert!(!accepted(
        &page(String::new(), MAX_SKIPPED_FRAMES + 1),
        to_desktop
    ));
}

#[test]
fn frame_origins_are_left_out_when_empty_and_stop_at_the_limit() {
    let to_desktop = Direction::ExtensionToDesktop;
    let Body::OpResult(empty) = page(String::new(), 0) else {
        unreachable!()
    };
    let text = serde_json::to_string(&empty).unwrap();
    assert!(!text.contains("frame_origins"), "{text}");
    let with = |count: usize| {
        let Body::OpResult(mut body) = page(String::new(), 0) else {
            unreachable!()
        };
        if let Some(OpOutput::ReadPage(read)) = body.result.as_mut() {
            read.frame_origins = vec![Origin::new("https://frame.example").unwrap(); count];
        }
        Body::OpResult(body)
    };
    assert!(accepted(&with(64), to_desktop));
    assert!(!accepted(&with(65), to_desktop));
}

#[test]
fn each_output_sample_reads_as_its_own_variant_only() {
    let image = JpegImage::new("_9j_2w").unwrap();
    let samples = [
        serde_json::to_value(ListTabsOutput {
            tabs: vec![TabInfo {
                tab: tab(),
                title: "Example".into(),
                origin: origin(),
            }],
        })
        .unwrap(),
        serde_json::to_value(ReadPageOutput {
            tab: tab(),
            origin: origin(),
            text: "Example".into(),
            cursor: None,
            skipped_frames: vec![SkippedFrame {
                origin: Some(origin()),
                reason: SkipReason::Ad,
            }],
            frame_origins: vec![Origin::new("https://frame.example").unwrap()],
        })
        .unwrap(),
        serde_json::to_value(ScreenshotOutput {
            tab: tab(),
            origin: origin(),
            image,
            width: 8,
            height: 8,
            masked: 0,
            frame_origins: vec![Origin::new("https://frame.example").unwrap()],
        })
        .unwrap(),
        serde_json::to_value(TabOutput {
            tab: tab(),
            origin: origin(),
        })
        .unwrap(),
        serde_json::to_value(ClosedTabOutput { tab: tab() }).unwrap(),
        serde_json::to_value(ActionOutput {
            tab: tab(),
            origin: origin(),
            effect: ActionEffect::None,
            selected: None,
            dialog: None,
            target: None,
            length_before: None,
            length_after: None,
            frame_origin: None,
            control: None,
        })
        .unwrap(),
        serde_json::to_value(WaitOutput {
            tab: tab(),
            met: false,
        })
        .unwrap(),
    ];
    for (i, sample) in samples.iter().enumerate() {
        let fits = [
            serde_json::from_value::<ListTabsOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<ReadPageOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<ScreenshotOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<TabOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<ClosedTabOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<ActionOutput>(sample.clone()).is_ok(),
            serde_json::from_value::<WaitOutput>(sample.clone()).is_ok(),
        ];
        let expected: Vec<bool> = (0..fits.len()).map(|j| j == i).collect();
        assert_eq!(fits.to_vec(), expected, "{sample}");
        let variant = match serde_json::from_value::<OpOutput>(sample.clone()).unwrap() {
            OpOutput::ListTabs(_) => 0,
            OpOutput::ReadPage(_) => 1,
            OpOutput::Screenshot(_) => 2,
            OpOutput::Tab(_) => 3,
            OpOutput::ClosedTab(_) => 4,
            OpOutput::Action(_) => 5,
            OpOutput::Wait(_) => 6,
        };
        assert_eq!(variant, i, "{sample}");
    }
}

#[test]
fn skip_reasons_are_closed() {
    for (reason, wire) in [
        (SkipReason::OriginNotAllowed, "\"origin_not_allowed\""),
        (SkipReason::Ad, "\"ad\""),
        (SkipReason::Unavailable, "\"unavailable\""),
    ] {
        assert_eq!(serde_json::to_string(&reason).unwrap(), wire);
    }
    assert!(serde_json::from_str::<SkipReason>("\"hidden\"").is_err());
}

#[test]
fn each_browse_op_carries_exactly_its_own_arguments() {
    let link = || Some(LinkRef::new("e12").unwrap());
    let url = || Some(PageUrl::new("https://example.com/").unwrap());
    let down = || Some(ScrollDirection::Down);
    let call = |op, tab: Option<TabRef>, link, url, direction| {
        Body::OpCall(OpCallBody {
            op,
            tab,
            cursor: None,
            link,
            url,
            direction,
            new_site: false,
            coordinate: None,
            region: None,
        })
    };
    let to_ext = Direction::DesktopToExtension;
    let t = || Some(tab());
    for body in [
        call(Op::Navigate, t(), link(), None, None),
        call(Op::Navigate, t(), None, url(), None),
        call(Op::OpenTab, t(), link(), None, None),
        call(Op::CloseTab, t(), None, None, None),
        call(Op::Scroll, t(), None, None, down()),
    ] {
        assert!(accepted(&body, to_ext), "{body:?}");
    }
    for body in [
        call(Op::Navigate, t(), link(), url(), None),
        call(Op::Navigate, t(), None, None, None),
        call(Op::Navigate, None, link(), None, None),
        call(Op::Navigate, t(), link(), None, down()),
        call(Op::OpenTab, t(), None, url(), None),
        call(Op::OpenTab, None, link(), None, None),
        call(Op::CloseTab, None, None, None, None),
        call(Op::CloseTab, t(), link(), None, None),
        call(Op::Scroll, t(), None, None, None),
        call(Op::Scroll, t(), link(), None, down()),
        call(Op::ReadPage, t(), link(), None, None),
        call(Op::Screenshot, t(), None, url(), None),
        call(Op::ListTabs, None, None, None, down()),
    ] {
        assert!(!accepted(&body, to_ext), "{body:?}");
    }
}

#[test]
fn new_site_is_left_out_when_false_and_marks_only_a_navigate_to_a_url() {
    let to_ext = Direction::DesktopToExtension;
    let navigate = |link: Option<LinkRef>, url: Option<PageUrl>, new_site| OpCallBody {
        op: Op::Navigate,
        tab: Some(tab()),
        cursor: None,
        link,
        url,
        direction: None,
        new_site,
        coordinate: None,
        region: None,
    };
    let url = || Some(PageUrl::new("https://new.example/a?q=1").unwrap());
    let plain = serde_json::to_string(&navigate(None, url(), false)).unwrap();
    assert!(!plain.contains("new_site"), "{plain}");
    let marked = navigate(None, url(), true);
    let text = serde_json::to_string(&marked).unwrap();
    assert!(text.ends_with(",\"new_site\":true}"), "{text}");
    assert_eq!(serde_json::from_str::<OpCallBody>(&text).unwrap(), marked);
    assert!(accepted(&Body::OpCall(marked), to_ext));
    let link = Some(LinkRef::new("e12").unwrap());
    assert!(!accepted(&Body::OpCall(navigate(link, None, true)), to_ext));
}

#[test]
fn site_approved_names_an_origin_and_no_tab_and_nav_navigated_both() {
    let event = |kind, tab: Option<TabRef>, origin: Option<Origin>| {
        Body::Event(EventBody {
            kind,
            tab,
            origin,
            title: None,
            blocker: None,
        })
    };
    let to_desktop = Direction::ExtensionToDesktop;
    assert!(accepted(
        &event(EventKind::SiteApproved, None, Some(origin())),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::SiteApproved, Some(tab()), Some(origin())),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::SiteApproved, None, None),
        to_desktop
    ));
    assert!(accepted(
        &event(EventKind::SiteDenied, None, Some(origin())),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::SiteDenied, Some(tab()), Some(origin())),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::SiteDenied, None, None),
        to_desktop
    ));
    assert!(accepted(
        &event(EventKind::NavNavigated, Some(tab()), Some(origin())),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::NavNavigated, Some(tab()), None),
        to_desktop
    ));
    assert!(!accepted(
        &event(EventKind::NavNavigated, None, Some(origin())),
        to_desktop
    ));
}

#[test]
fn a_session_policy_travels_to_the_extension_with_at_most_the_rule_limit() {
    let sites = |n: usize| SitesPolicy {
        mode: SitesMode::Ask,
        rules: (0..n)
            .map(|i| Site::new(format!("https://s{i}.example")).unwrap())
            .collect(),
    };
    let to_ext = Direction::DesktopToExtension;
    let policy = |n| {
        Body::SessionPolicy(SessionPolicyBody {
            level: Level::Browse,
            sites: sites(n),
            consent: ConsentMode::Ask,
        })
    };
    let open = |n| {
        Body::SessionOpen(SessionOpenBody {
            project_label: "demo".into(),
            level: Level::Browse,
            sites: sites(n),
            consent: ConsentMode::Relaxed,
        })
    };
    assert!(accepted(&policy(MAX_SITE_RULES), to_ext));
    assert!(accepted(&open(MAX_SITE_RULES), to_ext));
    assert!(!accepted(&policy(MAX_SITE_RULES + 1), to_ext));
    assert!(!accepted(&open(MAX_SITE_RULES + 1), to_ext));
    assert!(!accepted(&policy(0), Direction::ExtensionToDesktop));
}

#[test]
fn the_sites_fixture_is_what_the_policy_decides() {
    let sites = fixture("sites-v1.json");
    let denylist: Vec<&str> = sites["denylist"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().unwrap())
        .collect();
    assert_eq!(denylist, FIXED_DENYLIST);
    let cases = sites["cases"].as_array().unwrap();
    assert!(cases.iter().any(|c| c["allowed"] == true));
    assert!(cases.iter().any(|c| c["allowed"] == false));
    for case in cases {
        let policy = SitesPolicy {
            mode: SitesMode::List,
            rules: serde_json::from_value(case["rules"].clone()).unwrap(),
        };
        let origin = Origin::new(text(case, "origin")).unwrap();
        assert_eq!(
            Some(policy.allows(&origin)),
            case["allowed"].as_bool(),
            "{case}"
        );
        if denied(&origin) {
            assert_eq!(case["allowed"], false, "{case}");
        }
    }
}

fn screen_call(op: Op, coordinate: Option<[u16; 2]>, region: Option<[u16; 4]>) -> OpCallBody {
    OpCallBody {
        op,
        tab: Some(tab()),
        cursor: None,
        link: None,
        url: None,
        direction: (op == Op::Scroll).then_some(ScrollDirection::Down),
        new_site: false,
        coordinate,
        region,
    }
}

#[test]
fn a_scroll_point_and_a_screenshot_region_are_left_out_when_absent() {
    for op in [Op::Scroll, Op::Screenshot] {
        let text = serde_json::to_string(&screen_call(op, None, None)).unwrap();
        assert!(!text.contains("coordinate"), "{text}");
        assert!(!text.contains("region"), "{text}");
    }
    let scroll = screen_call(Op::Scroll, Some([812, 433]), None);
    let text = serde_json::to_string(&scroll).unwrap();
    assert!(text.ends_with(",\"coordinate\":[812,433]}"), "{text}");
    assert_eq!(serde_json::from_str::<OpCallBody>(&text).unwrap(), scroll);
    let shot = screen_call(Op::Screenshot, None, Some([700, 380, 920, 480]));
    let text = serde_json::to_string(&shot).unwrap();
    assert!(text.ends_with(",\"region\":[700,380,920,480]}"), "{text}");
    assert_eq!(serde_json::from_str::<OpCallBody>(&text).unwrap(), shot);
    for null in ["coordinate", "region"] {
        let text = format!(
            "{{\"op\":\"scroll\",\"tab\":\"t1\",\"cursor\":null,\"link\":null,\"url\":null,\"direction\":\"down\",\"{null}\":null}}"
        );
        assert!(serde_json::from_str::<OpCallBody>(&text).is_err(), "{text}");
    }
}

#[test]
fn a_point_travels_only_with_scroll_and_a_region_only_with_screenshot_from_its_corner() {
    let to_ext = Direction::DesktopToExtension;
    for body in [
        screen_call(Op::Scroll, Some([0, 0]), None),
        screen_call(Op::Scroll, Some([u16::MAX, u16::MAX]), None),
        screen_call(Op::Screenshot, None, Some([0, 0, 1, 1])),
        screen_call(Op::Screenshot, None, Some([700, 380, 920, 480])),
    ] {
        assert!(accepted(&Body::OpCall(body.clone()), to_ext), "{body:?}");
    }
    for body in [
        screen_call(Op::Screenshot, Some([1, 1]), None),
        screen_call(Op::ReadPage, Some([1, 1]), None),
        screen_call(Op::Scroll, None, Some([0, 0, 1, 1])),
        screen_call(Op::ReadPage, None, Some([0, 0, 1, 1])),
        screen_call(Op::Screenshot, None, Some([920, 380, 700, 480])),
        screen_call(Op::Screenshot, None, Some([700, 380, 700, 480])),
        screen_call(Op::Screenshot, None, Some([700, 480, 920, 380])),
        screen_call(Op::Screenshot, None, Some([700, 380, 920, 380])),
    ] {
        assert!(!accepted(&Body::OpCall(body.clone()), to_ext), "{body:?}");
    }
}

fn shot(frame_origins: Vec<Origin>) -> OpResultBody {
    OpResultBody {
        result: Some(OpOutput::Screenshot(ScreenshotOutput {
            tab: tab(),
            origin: origin(),
            image: JpegImage::new("_9j_2w").unwrap(),
            width: 8,
            height: 8,
            masked: 0,
            frame_origins,
        })),
        error: None,
    }
}

#[test]
fn the_frame_origins_of_a_screenshot_are_left_out_when_empty_and_stop_at_the_limit() {
    let to_desktop = Direction::ExtensionToDesktop;
    let text = serde_json::to_string(&shot(Vec::new())).unwrap();
    assert!(!text.contains("frame_origins"), "{text}");
    let frame = || Origin::new("https://euc-excel.officeapps.live.com").unwrap();
    let with = shot(vec![frame()]);
    let text = serde_json::to_string(&with).unwrap();
    assert!(
        text.contains(",\"frame_origins\":[\"https://euc-excel.officeapps.live.com\"]"),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<OpResultBody>(&text).unwrap(), with);
    assert!(accepted(
        &Body::OpResult(shot(vec![frame(); 64])),
        to_desktop
    ));
    assert!(!accepted(
        &Body::OpResult(shot(vec![frame(); 65])),
        to_desktop
    ));
}

#[test]
fn an_action_result_names_the_frame_of_its_point_only_when_it_has_one() {
    let action = |frame_origin: Option<Origin>| ActionOutput {
        tab: tab(),
        origin: origin(),
        effect: ActionEffect::None,
        selected: None,
        dialog: None,
        target: None,
        length_before: None,
        length_after: None,
        frame_origin,
        control: None,
    };
    let text = serde_json::to_string(&action(None)).unwrap();
    assert!(!text.contains("frame_origin"), "{text}");
    let pointed = action(Some(
        Origin::new("https://euc-excel.officeapps.live.com").unwrap(),
    ));
    let text = serde_json::to_string(&pointed).unwrap();
    assert!(
        text.ends_with(",\"frame_origin\":\"https://euc-excel.officeapps.live.com\"}"),
        "{text}"
    );
    assert_eq!(
        serde_json::from_str::<ActionOutput>(&text).unwrap(),
        pointed
    );
    let null = text.replace("\"https://euc-excel.officeapps.live.com\"}", "null}");
    assert!(
        serde_json::from_str::<ActionOutput>(&null).is_err(),
        "{null}"
    );
}

#[test]
fn the_sites_that_work_from_screenshots_are_left_out_when_empty_and_stop_at_the_rule_limit() {
    let to_ext = Direction::DesktopToExtension;
    let pages = |n: usize| SessionPagesBody {
        sensitive_pages: Vec::new(),
        show_actions: true,
        work_from_screenshots: (0..n)
            .map(|i| Origin::new(format!("https://s{i}.example")).unwrap())
            .collect(),
    };
    let text = serde_json::to_string(&pages(0)).unwrap();
    assert_eq!(text, "{\"sensitive_pages\":[],\"show_actions\":true}");
    let text = serde_json::to_string(&pages(1)).unwrap();
    assert_eq!(
        text,
        "{\"sensitive_pages\":[],\"show_actions\":true,\"work_from_screenshots\":[\"https://s0.example\"]}"
    );
    assert_eq!(
        serde_json::from_str::<SessionPagesBody>(&text).unwrap(),
        pages(1)
    );
    let sent = |n| {
        FrameSender::new(to_ext)
            .send(
                FrameId::new("a").unwrap(),
                None,
                Some(SessionId::new("s1").unwrap()),
                &Body::SessionPages(pages(n)),
            )
            .is_ok()
    };
    assert!(sent(MAX_SITE_RULES));
    assert!(!sent(MAX_SITE_RULES + 1));
}

#[test]
fn a_request_to_work_from_screenshots_names_an_origin_and_nothing_else() {
    let event = |tab: Option<TabRef>, origin: Option<Origin>, title: Option<String>| {
        Body::Event(EventBody {
            kind: EventKind::ScreenshotsRequest,
            tab,
            origin,
            title,
            blocker: None,
        })
    };
    let to_desktop = Direction::ExtensionToDesktop;
    assert_eq!(
        EventKind::from_wire("screenshots.request"),
        Some(EventKind::ScreenshotsRequest)
    );
    assert!(accepted(&event(None, Some(origin()), None), to_desktop));
    assert!(!accepted(
        &event(Some(tab()), Some(origin()), None),
        to_desktop
    ));
    assert!(!accepted(&event(None, None, None), to_desktop));
    assert!(!accepted(
        &event(None, Some(origin()), Some("Excel".into())),
        to_desktop
    ));
    let blocked = Body::Event(EventBody {
        kind: EventKind::ScreenshotsRequest,
        tab: None,
        origin: Some(origin()),
        title: None,
        blocker: Some(ExtensionId::new("nngceckbapebfimnlniiiahkandclblb").unwrap()),
    });
    assert!(!accepted(&blocked, to_desktop));
}
