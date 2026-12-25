//! Generated protocol files.

#![expect(
    clippy::unwrap_used,
    reason = "test code: panics on setup failure are acceptable"
)]

use std::path::Path;

use serde_json::{json, Value};
use speedwave_browser_protocol::{
    auth_transcript_hash, commitment, desktop_auth_proof, extension_auth_proof, extension_origin,
    pair_done_proof, pair_transcript_hash, pairing_code, pairing_key, protocol_schema,
    session_keys, ActionArgs, ActionEffect, ActionKind, ActionOutput, AuthHelloBody, AxRole, Body,
    BrowserBrand, BrowserInfo, ByeBody, ByeReason, Channel, Chord, ClickArgs, ClickPointArgs,
    ClosedTabOutput, ConsentAnswer, ConsentAnswerBody, ConsentId, ConsentMode, ConsentRequestBody,
    ControlChange, ControlState, DesktopHelloBody, DialogKind, DialogRespondArgs, Digest,
    Direction, EcdhKeyPair, EmptyBody, ErrorBody, ErrorCode, EventBody, EventKind, ExtHelloBody,
    ExtPolicy, ExtensionId, FrameId, FrameReceiver, FrameSender, HistoryStep, HostHelloBody,
    HoverArgs, InstallId, InstanceId, JpegImage, Key, KeyTarget, Level, Limits, LinkRef,
    ListTabsOutput, Modifier, MouseButton, NavigateArgs, Nonce, Op, OpCallBody, OpCancelBody,
    OpCommitBody, OpOutput, OpPrepareBody, OpPreparedBody, OpResultBody, Origin, PagePattern,
    PageUrl, PairOfferBody, PairRequestBody, PairRevealBody, PairRevokeBody, PairTranscript,
    PairingId, PrepareId, PreparedReport, PressChordArgs, PressKeyArgs, ProjectActiveBody,
    ProofBody, ReadPageOutput, ScreenshotOutput, ScrollDirection, SelectArgs, SessionCloseBody,
    SessionCloseReason, SessionId, SessionKeys, SessionOpenBody, SessionPagesBody,
    SessionPolicyBody, SessionRequestBody, Site, SiteRequestBody, SitesMode, SitesPolicy,
    SkipReason, SkippedFrame, TabInfo, TabOutput, TabRef, TypeArgs, TypeFocusArgs, UploadArgs,
    UploadFile, UserStep, WaitArgs, WaitOutput, ALLOWED_EXTENSION_IDS, FIXED_DENYLIST,
    MAX_FRAME_TO_DESKTOP, MAX_FRAME_TO_EXTENSION, MAX_PAGE_PATTERN_CHARS, MAX_PAGE_TEXT_CHARS,
    MAX_PREPARE_TTL_MS, MAX_SESSION_SENSITIVE_PAGES, MAX_SKIPPED_FRAMES, MAX_UPLOAD_BYTES,
    PROTOCOL_CURRENT,
};

const REGENERATE_ENV: &str = "SPEEDWAVE_REGENERATE";

struct Vector {
    ext: EcdhKeyPair,
    ext_scalar: [u8; 32],
    desktop: EcdhKeyPair,
    desktop_scalar: [u8; 32],
    pairing_id: PairingId,
    ext_install_id: InstallId,
    origin: String,
    desktop_nonce: Nonce,
    ext_nonce: Nonce,
    pair_nonce: Nonce,
    auth_nonce: Nonce,
}

fn counting(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start.wrapping_add(u8::try_from(i).unwrap()))
}

fn vector() -> Vector {
    let ext_scalar = counting(0x01);
    let desktop_scalar = counting(0x21);
    Vector {
        ext: EcdhKeyPair::from_scalar(&ext_scalar).unwrap(),
        ext_scalar,
        desktop: EcdhKeyPair::from_scalar(&desktop_scalar).unwrap(),
        desktop_scalar,
        pairing_id: PairingId::new([0x5a; 16]),
        ext_install_id: InstallId::new("6f9619ff-8b86-4d01-b42d-00c04fc964ff").unwrap(),
        origin: extension_origin(ALLOWED_EXTENSION_IDS[0]),
        desktop_nonce: Nonce::new(counting(0x41)),
        ext_nonce: Nonce::new(counting(0x61)),
        pair_nonce: Nonce::new(counting(0x81)),
        auth_nonce: Nonce::new(counting(0xa1)),
    }
}

fn id(text: &str) -> FrameId {
    FrameId::new(text).unwrap()
}

fn session() -> SessionId {
    SessionId::new("s1").unwrap()
}

fn tab() -> TabRef {
    TabRef::new("t1").unwrap()
}

fn origin() -> Origin {
    Origin::new("https://example.com").unwrap()
}

fn blocker() -> ExtensionId {
    ExtensionId::new("nngceckbapebfimnlniiiahkandclblb").unwrap()
}

fn lifecycle_event(kind: EventKind, tab: Option<TabRef>, blocker: Option<ExtensionId>) -> Body {
    Body::Event(EventBody {
        kind,
        tab,
        origin: None,
        title: None,
        blocker,
    })
}

fn call(op: Op, tab: Option<TabRef>) -> OpCallBody {
    OpCallBody {
        op,
        tab,
        cursor: None,
        link: None,
        url: None,
        direction: None,
        new_site: false,
        coordinate: None,
        region: None,
    }
}

fn element(text: &str) -> LinkRef {
    LinkRef::new(text).unwrap()
}

fn prepare(action: ActionArgs) -> OpPrepareBody {
    OpPrepareBody {
        prepare_id: PrepareId::new("p1").unwrap(),
        tab: tab(),
        action,
        ttl_ms: MAX_PREPARE_TTL_MS,
    }
}

fn wait(ms: Option<u32>, text: Option<&str>, navigation: Option<bool>) -> ActionArgs {
    ActionArgs::Wait(WaitArgs {
        ms,
        text: text.map(str::to_string),
        navigation,
    })
}

fn navigate(url: Option<&str>, link: Option<&str>, history: Option<HistoryStep>) -> ActionArgs {
    ActionArgs::Navigate(NavigateArgs {
        url: url.map(|u| PageUrl::new(u).unwrap()),
        link: link.map(element),
        history,
    })
}

fn dialog(accept: bool, prompt_text: Option<&str>) -> ActionArgs {
    ActionArgs::DialogRespond(DialogRespondArgs {
        accept,
        prompt_text: prompt_text.map(str::to_string),
    })
}

fn prepares() -> Vec<(&'static str, OpPrepareBody)> {
    vec![
        (
            "click",
            prepare(ActionArgs::Click(ClickArgs {
                element: element("e31"),
                button: MouseButton::Left,
                click_count: 1,
            })),
        ),
        (
            "right double click",
            prepare(ActionArgs::Click(ClickArgs {
                element: element("e31"),
                button: MouseButton::Right,
                click_count: 2,
            })),
        ),
        (
            "type",
            prepare(ActionArgs::Type(TypeArgs {
                element: element("e40"),
                text: "Gotowe, PR #12".into(),
                replace: false,
            })),
        ),
        (
            "type replacing the field",
            prepare(ActionArgs::Type(TypeArgs {
                element: element("e40"),
                text: "test".into(),
                replace: true,
            })),
        ),
        (
            "type clearing the field",
            prepare(ActionArgs::Type(TypeArgs {
                element: element("e40"),
                text: String::new(),
                replace: true,
            })),
        ),
        (
            "type unicode and control characters",
            prepare(ActionArgs::Type(TypeArgs {
                element: element("e40"),
                text: "Zażółć \"gęślą\" jaźń\n\t😀\u{7f}".into(),
                replace: false,
            })),
        ),
        (
            "select",
            prepare(ActionArgs::Select(SelectArgs {
                element: element("e22"),
                values: vec!["Code Review".into(), String::new()],
            })),
        ),
        (
            "press_key",
            prepare(ActionArgs::PressKey(PressKeyArgs {
                key: Key::ArrowDown,
                element: None,
            })),
        ),
        (
            "press_key on an element",
            prepare(ActionArgs::PressKey(PressKeyArgs {
                key: Key::Backspace,
                element: Some(element("e42")),
            })),
        ),
        (
            "hover",
            prepare(ActionArgs::Hover(HoverArgs {
                element: element("e9"),
            })),
        ),
        ("wait for a time", prepare(wait(Some(2000), None, None))),
        ("wait for a text", prepare(wait(None, Some("Saved"), None))),
        (
            "wait for a navigation",
            prepare(wait(None, None, Some(true))),
        ),
        ("dialog_respond", prepare(dialog(true, Some("tak")))),
        (
            "dialog_respond with an empty prompt",
            prepare(dialog(true, Some(""))),
        ),
        (
            "dialog_respond without a prompt",
            prepare(dialog(false, None)),
        ),
        (
            "upload",
            prepare(ActionArgs::Upload(UploadArgs {
                element: element("e50"),
                files: vec![
                    UploadFile {
                        path: "/Users/a/project/docs/raport.pdf".into(),
                        bytes: 52_311,
                    },
                    UploadFile {
                        path: "C:\\Users\\a\\project\\docs\\zał.png".into(),
                        bytes: 0,
                    },
                ],
            })),
        ),
        (
            "upload at the byte limit",
            prepare(ActionArgs::Upload(UploadArgs {
                element: element("e50"),
                files: vec![
                    UploadFile {
                        path: "C:\\Users\\a\\p\\x.txt".into(),
                        bytes: MAX_UPLOAD_BYTES - 1,
                    },
                    UploadFile {
                        path: "d:/p/y.txt".into(),
                        bytes: 1,
                    },
                ],
            })),
        ),
        (
            "navigate to a url",
            prepare(navigate(Some("https://example.com/a?b=c"), None, None)),
        ),
        (
            "navigate to a link",
            prepare(navigate(None, Some("e12"), None)),
        ),
        (
            "navigate back",
            prepare(navigate(None, None, Some(HistoryStep::Back))),
        ),
        ("close_tab", prepare(ActionArgs::CloseTab(EmptyBody {}))),
        (
            "click_point",
            prepare(ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [812, 433],
                click_count: 1,
                modifiers: vec![],
            })),
        ),
        (
            "click_point double with shift",
            prepare(ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [0, 1567],
                click_count: 2,
                modifiers: vec![Modifier::Shift],
            })),
        ),
        (
            "type_focus",
            prepare(ActionArgs::TypeFocus(TypeFocusArgs {
                text: "Jan\tKowalski\t1200\nŁódź".into(),
            })),
        ),
        (
            "press_chord",
            prepare(ActionArgs::PressChord(PressChordArgs {
                key: Chord::CtrlB,
                repeat: 1,
            })),
        ),
        (
            "press_chord repeated",
            prepare(ActionArgs::PressChord(PressChordArgs {
                key: Chord::CtrlShiftArrowDown,
                repeat: 100,
            })),
        ),
    ]
}

fn basis() -> Digest {
    Digest::new(counting(0xc1))
}

fn action_digest_vector() -> Value {
    let cases: Vec<Value> = prepares()
        .into_iter()
        .map(|(name, body)| {
            json!({
                "name": name,
                "body": serde_json::to_string(&body).unwrap(),
                "action_digest": body.action_digest(&session(), &basis()).to_text(),
            })
        })
        .collect();
    json!({ "session": session().as_str(), "basis": basis().to_text(), "cases": cases })
}

fn field_steps_vector() -> Value {
    let cases: Vec<Value> = ActionKind::ALL
        .iter()
        .flat_map(|kind| {
            std::iter::once(None)
                .chain(UserStep::ALL.iter().copied().map(Some))
                .map(move |step| {
                    json!({
                        "kind": kind.as_str(),
                        "user_step": step.map(UserStep::as_str),
                        "field_step": step.is_some_and(|s| s.is_field_step(*kind)),
                    })
                })
        })
        .collect();
    json!({ "cases": cases })
}

fn typing_report(user_step: Option<UserStep>) -> PreparedReport {
    let typing = prepares().swap_remove(2).1;
    PreparedReport {
        kind: ActionKind::Input,
        user_step,
        top_origin: origin(),
        frame_origin: Origin::new("https://frame.example").unwrap(),
        destination_origin: None,
        basis_digest: basis(),
        action_digest: typing.action_digest(&session(), &basis()),
        step_field: None,
    }
}

fn sites(mode: SitesMode, rules: &[&str]) -> SitesPolicy {
    SitesPolicy {
        mode,
        rules: rules.iter().map(|r| Site::new(*r).unwrap()).collect(),
    }
}

fn tiny_jpeg() -> JpegImage {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00];
    bytes.extend([1; 64]);
    bytes.extend([
        0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
    ]);
    for class in [0x00, 0x10] {
        bytes.extend([0xFF, 0xC4, 0x00, 0x14, class, 0x01]);
        bytes.extend([0; 15]);
        bytes.push(0x00);
    }
    bytes.extend([
        0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x3F, 0xFF, 0xD9,
    ]);
    JpegImage::new(base64url(&bytes)).unwrap()
}

fn limits() -> Limits {
    Limits {
        max_frame_to_extension: MAX_FRAME_TO_EXTENSION as u64,
        max_frame_to_desktop: MAX_FRAME_TO_DESKTOP as u64,
    }
}

fn desktop_hello(v: &Vector) -> Body {
    Body::DesktopHello(DesktopHelloBody {
        protocol_min: PROTOCOL_CURRENT,
        protocol_max: PROTOCOL_CURRENT,
        desktop_version: "0.0.0".into(),
        capabilities: vec![],
        desktop_nonce: v.desktop_nonce,
        instance: InstanceId::new("0123456789abcdef").unwrap(),
        limits: limits(),
    })
}

fn ext_hello(v: &Vector) -> Body {
    Body::ExtHello(ExtHelloBody {
        protocol_min: PROTOCOL_CURRENT,
        protocol_max: PROTOCOL_CURRENT,
        ext_version: "0.0.0".into(),
        channel: Channel::Dev,
        capabilities: vec!["future.capability".into()],
        ext_install_id: v.ext_install_id.clone(),
        pairing_id: Some(v.pairing_id),
        browser: BrowserInfo {
            brand: BrowserBrand::new("Google Chrome").unwrap(),
            major: 140,
        },
        limits: limits(),
        policy: ExtPolicy { managed: false },
        halted: false,
        lost_sessions: vec![],
    })
}

fn auth_hello(v: &Vector) -> Body {
    Body::AuthHello(AuthHelloBody {
        pairing_id: v.pairing_id,
        ext_nonce: v.auth_nonce,
    })
}

struct Derived {
    z: [u8; 32],
    t_pair: [u8; 32],
    k: [u8; 32],
    code: String,
    pair_done: String,
    hellos: [String; 3],
    hello_mac_inputs: [Vec<u8>; 3],
    t_auth: [u8; 32],
    desktop_proof: String,
    extension_proof: String,
    keys: SessionKeys,
}

fn derive(v: &Vector) -> Derived {
    let ext_pub = v.ext.public_key();
    let desktop_pub = v.desktop.public_key();
    let z = v.desktop.shared_secret(&ext_pub).unwrap();
    let t_pair = pair_transcript_hash(&PairTranscript {
        pairing_id: &v.pairing_id,
        ext_install_id: &v.ext_install_id,
        origin: &v.origin,
        desktop_nonce: &v.desktop_nonce,
        ext_pub: &ext_pub,
        ext_nonce: &v.ext_nonce,
        desktop_pub: &desktop_pub,
        pair_nonce: &v.pair_nonce,
    });
    let k = pairing_key(&z, &t_pair);
    let mut to_ext = FrameSender::new(Direction::DesktopToExtension);
    let mut to_desktop = FrameSender::new(Direction::ExtensionToDesktop);
    let hellos = [
        to_ext
            .send(id("d1"), None, None, &desktop_hello(v))
            .unwrap(),
        to_desktop
            .send(id("e1"), None, None, &ext_hello(v))
            .unwrap(),
        to_desktop
            .send(id("e2"), None, None, &auth_hello(v))
            .unwrap(),
    ];
    let mut desktop_side = FrameReceiver::new(Direction::ExtensionToDesktop);
    let mut ext_side = FrameReceiver::new(Direction::DesktopToExtension);
    let hello_mac_inputs = [
        ext_side.receive(hellos[0].as_bytes()).unwrap().mac_input(),
        desktop_side
            .receive(hellos[1].as_bytes())
            .unwrap()
            .mac_input(),
        desktop_side
            .receive(hellos[2].as_bytes())
            .unwrap()
            .mac_input(),
    ];
    let t_auth = auth_transcript_hash(
        &hello_mac_inputs[0],
        &hello_mac_inputs[1],
        &hello_mac_inputs[2],
    );
    Derived {
        z: *z.as_bytes(),
        t_pair: *t_pair.as_bytes(),
        k: *k.as_bytes(),
        code: pairing_code(&t_pair),
        pair_done: pair_done_proof(&k, &t_pair).to_text(),
        desktop_proof: desktop_auth_proof(&k, &t_auth).to_text(),
        extension_proof: extension_auth_proof(&k, &t_auth).to_text(),
        keys: session_keys(&k, &t_auth),
        hellos,
        hello_mac_inputs,
        t_auth: *t_auth.as_bytes(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key_json(scalar: &[u8; 32], pair: &EcdhKeyPair) -> Value {
    let public = pair.public_key();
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

fn authenticated_sender(direction: Direction, keys: &SessionKeys) -> FrameSender {
    let mut sender = FrameSender::new(direction);
    let key = match direction {
        Direction::DesktopToExtension => &keys.desktop_to_extension,
        Direction::ExtensionToDesktop => &keys.extension_to_desktop,
    };
    sender.authenticate(speedwave_browser_protocol::DirectionKey::from_bytes(
        *key.as_bytes(),
    ));
    sender
}

fn crypto_vector(v: &Vector, d: &Derived) -> Value {
    let auth_ok = authenticated_sender(Direction::DesktopToExtension, &d.keys)
        .send(id("d9"), Some(id("e3")), None, &Body::AuthOk(EmptyBody {}))
        .unwrap();
    json!({
        "description": "Test-only keys and nonces. Binary values are base64url without padding; mac inputs too.",
        "ext_key": key_json(&v.ext_scalar, &v.ext),
        "desktop_key": key_json(&v.desktop_scalar, &v.desktop),
        "pairing_id": v.pairing_id.to_text(),
        "ext_install_id": v.ext_install_id.as_str(),
        "origin": v.origin,
        "desktop_nonce": v.desktop_nonce.to_text(),
        "ext_nonce": v.ext_nonce.to_text(),
        "pair_nonce": v.pair_nonce.to_text(),
        "auth_ext_nonce": v.auth_nonce.to_text(),
        "commitment": commitment(&v.ext.public_key(), &v.ext_nonce).to_text(),
        "z": base64url(&d.z),
        "t_pair": base64url(&d.t_pair),
        "k": base64url(&d.k),
        "code": d.code,
        "pair_done_proof": d.pair_done,
        "desktop_hello_frame": d.hellos[0],
        "ext_hello_frame": d.hellos[1],
        "auth_hello_frame": d.hellos[2],
        "desktop_hello_mac_input": base64url(&d.hello_mac_inputs[0]),
        "ext_hello_mac_input": base64url(&d.hello_mac_inputs[1]),
        "auth_hello_mac_input": base64url(&d.hello_mac_inputs[2]),
        "t_auth": base64url(&d.t_auth),
        "desktop_auth_proof": d.desktop_proof,
        "extension_auth_proof": d.extension_proof,
        "k_d2e": base64url(d.keys.desktop_to_extension.as_bytes()),
        "k_e2d": base64url(d.keys.extension_to_desktop.as_bytes()),
        "mac_frame": { "key": "k_d2e", "frame": auth_ok },
    })
}

fn base64url(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn valid_frames(v: &Vector, d: &Derived) -> Vec<Value> {
    let pre_auth: Vec<(&str, Direction, Body)> = vec![
        (
            "host.hello",
            Direction::ExtensionToDesktop,
            Body::HostHello(HostHelloBody {
                host_version: "0.0.0".into(),
                origin: v.origin.clone(),
            }),
        ),
        (
            "desktop.hello",
            Direction::DesktopToExtension,
            desktop_hello(v),
        ),
        ("ext.hello", Direction::ExtensionToDesktop, ext_hello(v)),
        (
            "pair.request",
            Direction::ExtensionToDesktop,
            Body::PairRequest(PairRequestBody {
                commitment: commitment(&v.ext.public_key(), &v.ext_nonce),
            }),
        ),
        (
            "pair.offer",
            Direction::DesktopToExtension,
            Body::PairOffer(PairOfferBody {
                pairing_id: v.pairing_id,
                desktop_pub: v.desktop.public_key(),
                pair_nonce: v.pair_nonce,
            }),
        ),
        (
            "pair.reveal",
            Direction::ExtensionToDesktop,
            Body::PairReveal(PairRevealBody {
                ext_pub: v.ext.public_key(),
                ext_nonce: v.ext_nonce,
                label: "Work profile".into(),
            }),
        ),
        (
            "pair.done",
            Direction::DesktopToExtension,
            Body::PairDone(ProofBody {
                proof: Nonce::from_text(&d.pair_done).unwrap(),
            }),
        ),
        ("auth.hello", Direction::ExtensionToDesktop, auth_hello(v)),
        (
            "auth.challenge",
            Direction::DesktopToExtension,
            Body::AuthChallenge(ProofBody {
                proof: Nonce::from_text(&d.desktop_proof).unwrap(),
            }),
        ),
        (
            "auth.response",
            Direction::ExtensionToDesktop,
            Body::AuthResponse(ProofBody {
                proof: Nonce::from_text(&d.extension_proof).unwrap(),
            }),
        ),
        (
            "error",
            Direction::DesktopToExtension,
            Body::Error(ErrorBody {
                code: ErrorCode::PairingNotStarted,
            }),
        ),
        (
            "bye",
            Direction::ExtensionToDesktop,
            Body::Bye(ByeBody {
                reason: ByeReason::Shutdown,
            }),
        ),
    ];
    let authenticated: Vec<(&str, Direction, Option<SessionId>, Body)> = vec![
        (
            "auth.ok",
            Direction::DesktopToExtension,
            None,
            Body::AuthOk(EmptyBody {}),
        ),
        (
            "project.active",
            Direction::DesktopToExtension,
            None,
            Body::ProjectActive(ProjectActiveBody {
                project_label: Some("demo".into()),
            }),
        ),
        (
            "project.active without a project",
            Direction::DesktopToExtension,
            None,
            Body::ProjectActive(ProjectActiveBody {
                project_label: None,
            }),
        ),
        (
            "session.request",
            Direction::ExtensionToDesktop,
            None,
            Body::SessionRequest(SessionRequestBody {
                project_label: "demo".into(),
            }),
        ),
        (
            "session.open",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionOpen(SessionOpenBody {
                project_label: "demo".into(),
                level: Level::View,
                sites: sites(SitesMode::List, &["https://example.com", "*.example.org"]),
                consent: ConsentMode::Ask,
            }),
        ),
        (
            "session.policy",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionPolicy(SessionPolicyBody {
                level: Level::Browse,
                sites: sites(SitesMode::Ask, &[]),
                consent: ConsentMode::Relaxed,
            }),
        ),
        (
            "session.pages",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionPages(SessionPagesBody {
                sensitive_pages: ["gitlab.example.com/-/user_settings/*", "*.bank.example"]
                    .into_iter()
                    .map(|p| PagePattern::new(p).unwrap())
                    .collect(),
                show_actions: true,
                work_from_screenshots: vec![],
            }),
        ),
        (
            "session.pages with sites that work from screenshots",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionPages(SessionPagesBody {
                sensitive_pages: vec![],
                show_actions: true,
                work_from_screenshots: vec![
                    Origin::new("https://euc-excel.officeapps.live.com").unwrap(),
                    Origin::new("https://docs.google.com").unwrap(),
                ],
            }),
        ),
        (
            "session.stop",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionStop(EmptyBody {}),
        ),
        (
            "site.request",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SiteRequest(SiteRequestBody {
                origin: Origin::new("http://homeassistant.local:8123").unwrap(),
            }),
        ),
        (
            "session.close",
            Direction::DesktopToExtension,
            Some(session()),
            Body::SessionClose(SessionCloseBody {
                reason: SessionCloseReason::Closed,
            }),
        ),
        (
            "op.call list_tabs",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(call(Op::ListTabs, None)),
        ),
        (
            "op.call read_page",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(call(Op::ReadPage, Some(tab()))),
        ),
        (
            "op.call read_page with a cursor",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                cursor: Some(u32::try_from(MAX_PAGE_TEXT_CHARS).unwrap()),
                ..call(Op::ReadPage, Some(tab()))
            }),
        ),
        (
            "op.call screenshot",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(call(Op::Screenshot, Some(tab()))),
        ),
        (
            "op.call navigate to a link",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                link: Some(LinkRef::new("e12").unwrap()),
                ..call(Op::Navigate, Some(tab()))
            }),
        ),
        (
            "op.call navigate to a url",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                url: Some(PageUrl::new("https://example.com/").unwrap()),
                ..call(Op::Navigate, Some(tab()))
            }),
        ),
        (
            "op.call navigate to an address on a new site",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                url: Some(PageUrl::new("https://new.example/search?q=1").unwrap()),
                new_site: true,
                ..call(Op::Navigate, Some(tab()))
            }),
        ),
        (
            "op.call open_tab",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                link: Some(LinkRef::new("e12").unwrap()),
                ..call(Op::OpenTab, Some(tab()))
            }),
        ),
        (
            "op.call close_tab",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(call(Op::CloseTab, Some(tab()))),
        ),
        (
            "op.call scroll",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                direction: Some(ScrollDirection::Down),
                ..call(Op::Scroll, Some(tab()))
            }),
        ),
        (
            "op.call scroll at a point",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                direction: Some(ScrollDirection::Down),
                coordinate: Some([812, 433]),
                ..call(Op::Scroll, Some(tab()))
            }),
        ),
        (
            "op.call screenshot of a region",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCall(OpCallBody {
                region: Some([700, 380, 920, 480]),
                ..call(Op::Screenshot, Some(tab()))
            }),
        ),
        (
            "op.result list_tabs",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ListTabs(ListTabsOutput {
                    tabs: vec![TabInfo {
                        tab: tab(),
                        title: "Example".into(),
                        origin: origin(),
                    }],
                })),
                error: None,
            }),
        ),
        (
            "op.result read_page",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ReadPage(ReadPageOutput {
                    tab: tab(),
                    origin: origin(),
                    text: "Example Domain".into(),
                    cursor: None,
                    skipped_frames: vec![],
                    frame_origins: vec![],
                })),
                error: None,
            }),
        ),
        (
            "op.result read_page with a cursor and skipped frames",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ReadPage(ReadPageOutput {
                    tab: tab(),
                    origin: origin(),
                    text: "# Example Domain\n[More information](#e12)".into(),
                    cursor: Some(42),
                    skipped_frames: vec![
                        SkippedFrame {
                            origin: Some(Origin::new("https://ads.example").unwrap()),
                            reason: SkipReason::Ad,
                        },
                        SkippedFrame {
                            origin: Some(Origin::new("https://other.example").unwrap()),
                            reason: SkipReason::OriginNotAllowed,
                        },
                        SkippedFrame {
                            origin: None,
                            reason: SkipReason::Unavailable,
                        },
                    ],
                    frame_origins: vec![],
                })),
                error: None,
            }),
        ),
        (
            "op.result read_page in an act session with frame origins",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ReadPage(ReadPageOutput {
                    tab: tab(),
                    origin: origin(),
                    text: "Report\n[Frame 1: https://euc-excel.officeapps.live.com]\nfield [Name Box](#e3)".into(),
                    cursor: None,
                    skipped_frames: vec![],
                    frame_origins: vec![Origin::new("https://euc-excel.officeapps.live.com").unwrap()],
                })),
                error: None,
            }),
        ),
        (
            "op.result screenshot",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Screenshot(ScreenshotOutput {
                    tab: tab(),
                    origin: origin(),
                    image: tiny_jpeg(),
                    width: 8,
                    height: 8,
                    masked: 1,
                    frame_origins: vec![],
                })),
                error: None,
            }),
        ),
        (
            "op.result screenshot with frame origins",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Screenshot(ScreenshotOutput {
                    tab: tab(),
                    origin: origin(),
                    image: tiny_jpeg(),
                    width: 8,
                    height: 8,
                    masked: 0,
                    frame_origins: vec![
                        Origin::new("https://euc-excel.officeapps.live.com").unwrap(),
                    ],
                })),
                error: None,
            }),
        ),
        (
            "op.result tab",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Tab(TabOutput {
                    tab: tab(),
                    origin: origin(),
                })),
                error: None,
            }),
        ),
        (
            "op.result close_tab",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::ClosedTab(ClosedTabOutput { tab: tab() })),
                error: None,
            }),
        ),
        (
            "op.result error",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: None,
                error: Some(ErrorCode::TabNotInSession),
            }),
        ),
        (
            "event",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::TabAdded,
                tab: Some(tab()),
                origin: Some(origin()),
                title: Some("Example".into()),
                blocker: None,
            }),
        ),
        (
            "session.close from the extension",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::SessionClose(SessionCloseBody {
                reason: SessionCloseReason::TabsClosed,
            }),
        ),
        (
            "event tab.paused",
            Direction::ExtensionToDesktop,
            Some(session()),
            lifecycle_event(EventKind::TabPaused, Some(tab()), Some(blocker())),
        ),
        (
            "event tab.resumed",
            Direction::ExtensionToDesktop,
            Some(session()),
            lifecycle_event(EventKind::TabResumed, Some(tab()), None),
        ),
        (
            "event resume",
            Direction::ExtensionToDesktop,
            Some(session()),
            lifecycle_event(EventKind::Resume, None, None),
        ),
        (
            "event site.approved",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::SiteApproved,
                tab: None,
                origin: Some(origin()),
                title: None,
                blocker: None,
            }),
        ),
        (
            "event site.denied",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::SiteDenied,
                tab: None,
                origin: Some(origin()),
                title: None,
                blocker: None,
            }),
        ),
        (
            "event screenshots.request",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::ScreenshotsRequest,
                tab: None,
                origin: Some(Origin::new("https://euc-excel.officeapps.live.com").unwrap()),
                title: None,
                blocker: None,
            }),
        ),
        (
            "event nav.navigated",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::NavNavigated,
                tab: Some(tab()),
                origin: Some(origin()),
                title: None,
                blocker: None,
            }),
        ),
        (
            "op.prepared",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpPrepared(OpPreparedBody {
                prepare_id: PrepareId::new("p1").unwrap(),
                report: Some(PreparedReport {
                    destination_origin: Some(origin()),
                    kind: ActionKind::Submit,
                    ..typing_report(None)
                }),
                error: None,
            }),
        ),
        (
            "op.prepared user step",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpPrepared(OpPreparedBody {
                prepare_id: PrepareId::new("p1").unwrap(),
                report: Some(typing_report(Some(UserStep::Password))),
                error: None,
            }),
        ),
        (
            "op.prepared user step with its field",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpPrepared(OpPreparedBody {
                prepare_id: PrepareId::new("p1").unwrap(),
                report: Some(PreparedReport {
                    step_field: Some("Password".to_owned()),
                    ..typing_report(Some(UserStep::Password))
                }),
                error: None,
            }),
        ),
        (
            "op.prepared error",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpPrepared(OpPreparedBody {
                prepare_id: PrepareId::new("p1").unwrap(),
                report: None,
                error: Some(ErrorCode::StaleRef),
            }),
        ),
        (
            "op.commit",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCommit(OpCommitBody {
                prepare_id: PrepareId::new("p1").unwrap(),
                action_digest: typing_report(None).action_digest,
            }),
        ),
        (
            "op.cancel",
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpCancel(OpCancelBody {
                prepare_id: PrepareId::new("p1").unwrap(),
            }),
        ),
        (
            "consent.request",
            Direction::DesktopToExtension,
            Some(session()),
            Body::ConsentRequest(ConsentRequestBody {
                consent_id: ConsentId::new("k1").unwrap(),
                prepare_id: PrepareId::new("p1").unwrap(),
                action_digest: typing_report(None).action_digest,
                task_allowed: true,
            }),
        ),
        (
            "consent.answer",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::ConsentAnswer(ConsentAnswerBody {
                consent_id: ConsentId::new("k1").unwrap(),
                action_digest: typing_report(None).action_digest,
                answer: ConsentAnswer::Once,
            }),
        ),
        (
            "op.result action",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::Navigated,
                    selected: None,
                    dialog: None,
                    target: None,
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result click on a checkbox",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::None,
                    selected: None,
                    dialog: None,
                    target: None,
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: Some(ControlChange {
                        before: vec![ControlState::Unchecked],
                        after: Some(vec![ControlState::Checked]),
                    }),
                })),
                error: None,
            }),
        ),
        (
            "op.result press_key",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::None,
                    selected: None,
                    dialog: None,
                    target: Some(KeyTarget {
                        role: AxRole::new("textbox").unwrap(),
                        name: "Notatki".into(),
                    }),
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result click_point",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::None,
                    selected: None,
                    dialog: None,
                    target: Some(KeyTarget {
                        role: AxRole::new("canvas").unwrap(),
                        name: String::new(),
                    }),
                    length_before: None,
                    length_after: None,
                    frame_origin: Some(
                        Origin::new("https://euc-excel.officeapps.live.com").unwrap(),
                    ),
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result type",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::None,
                    selected: None,
                    dialog: None,
                    target: None,
                    length_before: Some(8),
                    length_after: Some(4),
                    frame_origin: None,
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result select",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::None,
                    selected: Some(vec!["Code Review".into()]),
                    dialog: None,
                    target: None,
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result dialog",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Action(ActionOutput {
                    tab: tab(),
                    origin: origin(),
                    effect: ActionEffect::Dialog,
                    selected: None,
                    dialog: Some(DialogKind::Confirm),
                    target: None,
                    length_before: None,
                    length_after: None,
                    frame_origin: None,
                    control: None,
                })),
                error: None,
            }),
        ),
        (
            "op.result wait",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: Some(OpOutput::Wait(WaitOutput {
                    tab: tab(),
                    met: true,
                })),
                error: None,
            }),
        ),
        (
            "op.result commit error",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: None,
                error: Some(ErrorCode::TargetChanged),
            }),
        ),
        (
            "op.result commit target obscured",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: None,
                error: Some(ErrorCode::TargetObscured),
            }),
        ),
        (
            "op.result commit input unconfirmed",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::OpResult(OpResultBody {
                result: None,
                error: Some(ErrorCode::InputUnconfirmed),
            }),
        ),
        (
            "event consent.pending",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::ConsentPending,
                tab: Some(tab()),
                origin: None,
                title: None,
                blocker: None,
            }),
        ),
        (
            "event action.started",
            Direction::ExtensionToDesktop,
            Some(session()),
            Body::Event(EventBody {
                kind: EventKind::ActionStarted,
                tab: Some(tab()),
                origin: None,
                title: None,
                blocker: None,
            }),
        ),
        (
            "pair.revoke",
            Direction::ExtensionToDesktop,
            None,
            Body::PairRevoke(PairRevokeBody {
                pairing_id: v.pairing_id,
            }),
        ),
    ];
    let authenticated = authenticated
        .into_iter()
        .map(|(name, direction, session, body)| (name.to_string(), direction, session, body));
    let prepared = prepares().into_iter().map(|(name, body)| {
        (
            format!("op.prepare {name}"),
            Direction::DesktopToExtension,
            Some(session()),
            Body::OpPrepare(body),
        )
    });
    let mut out = Vec::new();
    for (name, direction, body) in pre_auth {
        let frame = FrameSender::new(direction)
            .send(id("f1"), None, None, &body)
            .unwrap();
        out.push(json!({ "name": name, "direction": direction_name(direction), "key": null, "frame": frame }));
    }
    for (name, direction, session, body) in authenticated.chain(prepared) {
        let frame = authenticated_sender(direction, &d.keys)
            .send(id("f1"), Some(id("r1")), session, &body)
            .unwrap();
        out.push(json!({ "name": name, "direction": direction_name(direction), "key": key_name(direction), "frame": frame }));
    }
    out
}

fn sites_vector() -> Value {
    let cases: &[(&[&str], &str, bool)] = &[
        (&["https://example.com"], "https://example.com", true),
        (&["https://example.com"], "http://example.com", false),
        (&["https://example.com"], "https://example.com:8443", false),
        (&["https://example.com"], "https://www.example.com", false),
        (
            &["https://example.com:8443"],
            "https://example.com:8443",
            true,
        ),
        (&["http://localhost:3000"], "http://localhost:3000", true),
        (&["http://localhost:3000"], "http://localhost:3001", false),
        (&["*.example.com"], "https://example.com", true),
        (&["*.example.com"], "https://docs.example.com", true),
        (&["*.example.com"], "https://a.b.example.com", true),
        (&["*.example.com"], "http://docs.example.com", false),
        (&["*.example.com"], "https://docs.example.com:8443", false),
        (&["*.example.com"], "https://badexample.com", false),
        (&["*.example.com"], "https://example.com.evil.test", false),
        (&["*.google.com"], "https://docs.google.com", true),
        (&["*.google.com"], "https://accounts.google.com", false),
        (
            &["https://accounts.google.com"],
            "https://accounts.google.com",
            false,
        ),
        (&["*.1password.com"], "https://my.1password.com", false),
        (&["*.lastpass.com"], "https://lastpass.com", false),
        (
            &["http://chromewebstore.google.com:8080"],
            "http://chromewebstore.google.com:8080",
            false,
        ),
        (&[], "https://example.com", false),
        (
            &["https://example.com", "*.example.org"],
            "https://wiki.example.org",
            true,
        ),
        (
            &["*.example.com"],
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda",
            false,
        ),
    ];
    let cases: Vec<Value> = cases
        .iter()
        .map(|(rules, origin, expected)| {
            let allowed = sites(SitesMode::List, rules).allows(&Origin::new(*origin).unwrap());
            assert_eq!(allowed, *expected, "{rules:?} {origin}");
            json!({ "rules": rules, "origin": origin, "allowed": allowed })
        })
        .collect();
    json!({ "denylist": FIXED_DENYLIST, "cases": cases })
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::DesktopToExtension => "desktop_to_extension",
        Direction::ExtensionToDesktop => "extension_to_desktop",
    }
}

fn key_name(direction: Direction) -> &'static str {
    match direction {
        Direction::DesktopToExtension => "k_d2e",
        Direction::ExtensionToDesktop => "k_e2d",
    }
}

fn frame_of(valid: &[Value], name: &str) -> String {
    valid
        .iter()
        .find(|f| f["name"] == name)
        .and_then(|f| f["frame"].as_str())
        .unwrap()
        .to_string()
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
        "key": key,
        "frames": frames,
        "pad_to_bytes": null,
        "expected_error": code.as_str(),
    })
}

fn invalid_frames(valid: &[Value], d: &Derived) -> Vec<Value> {
    use Direction::{DesktopToExtension as ToExt, ExtensionToDesktop as ToDesktop};
    let error_frame = frame_of(valid, "error");
    let bye = frame_of(valid, "bye");
    let ext_hello = frame_of(valid, "ext.hello");
    let op_call = frame_of(valid, "op.call read_page");
    let session_close = frame_of(valid, "session.close");
    let op_result = frame_of(valid, "op.result read_page");
    let auth_hello = frame_of(valid, "auth.hello");
    let flipped_mac = {
        let parsed: Value = serde_json::from_str(&op_call).unwrap();
        let mac = parsed["mac"].as_str().unwrap();
        let first = if mac.starts_with('A') { "B" } else { "A" };
        op_call.replacen(mac, &format!("{first}{}", &mac[1..]), 1)
    };
    let wrong_seq = {
        let mut sender = authenticated_sender(ToExt, &d.keys);
        sender
            .send(
                id("f0"),
                None,
                Some(session()),
                &Body::SessionClose(SessionCloseBody {
                    reason: SessionCloseReason::Closed,
                }),
            )
            .unwrap();
        sender
            .send(
                id("f1"),
                None,
                Some(session()),
                &Body::SessionClose(SessionCloseBody {
                    reason: SessionCloseReason::Closed,
                }),
            )
            .unwrap()
    };
    let reflected = authenticated_sender(ToExt, &d.keys)
        .send(
            id("f1"),
            None,
            None,
            &Body::Error(ErrorBody {
                code: ErrorCode::Internal,
            }),
        )
        .unwrap();
    let both_set = {
        let parsed: Value = serde_json::from_str(&op_result).unwrap();
        let body = parsed["body"].as_str().unwrap();
        resend(
            ToDesktop,
            &d.keys,
            "op.result",
            &body.replacen("\"error\":null", "\"error\":\"INTERNAL\"", 1),
        )
    };
    let long_title = format!("\"title\":\"{}\"", "a".repeat(513));
    let listed_title_too_long = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "op.result list_tabs")).unwrap();
        let body = parsed["body"].as_str().unwrap();
        resend(
            ToDesktop,
            &d.keys,
            "op.result",
            &body.replacen("\"title\":\"Example\"", &long_title, 1),
        )
    };
    let event_title_too_long = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "event")).unwrap();
        let body = parsed["body"].as_str().unwrap();
        resend(
            ToDesktop,
            &d.keys,
            "event",
            &body.replacen("\"title\":\"Example\"", &long_title, 1),
        )
    };
    let paused_body = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "event tab.paused")).unwrap();
        parsed["body"].as_str().unwrap().to_string()
    };
    let blocker_not_an_extension_id = resend(
        ToDesktop,
        &d.keys,
        "event",
        &paused_body.replacen(blocker().as_str(), "nngceckbapebfimnlniiiahkandclblq", 1),
    );
    let event_without_blocker = resend(
        ToDesktop,
        &d.keys,
        "event",
        &paused_body.replacen(&format!(",\"blocker\":\"{}\"", blocker()), "", 1),
    );
    let session_request_without_project = resend(ToDesktop, &d.keys, "session.request", "{}");
    let unknown_close_reason = {
        let parsed: Value =
            serde_json::from_str(&frame_of(valid, "session.close from the extension")).unwrap();
        let body = parsed["body"].as_str().unwrap();
        resend(
            ToDesktop,
            &d.keys,
            "session.close",
            &body.replacen("tabs_closed", "tab_closed", 1),
        )
    };
    let changed = |name: &str, direction: Direction, from: &str, to: &str| {
        let parsed: Value = serde_json::from_str(&frame_of(valid, name)).unwrap();
        let body = parsed["body"].as_str().unwrap();
        assert!(body.contains(from), "{name} has no {from}");
        resend(
            direction,
            &d.keys,
            parsed["type"].as_str().unwrap(),
            &body.replacen(from, to, 1),
        )
    };
    let too_many_skipped = format!(
        "\"skipped_frames\":[{}]",
        vec!["{\"origin\":null,\"reason\":\"unavailable\"}"; MAX_SKIPPED_FRAMES + 1].join(",")
    );
    let too_many_frame_origins = format!(
        "\"frame_origins\":[{}]",
        vec!["\"https://frame.example\""; 65].join(",")
    );
    let act_cases = [
        (
            "press_key with Tab",
            "op.prepare press_key",
            ToExt,
            "\"ArrowDown\"",
            "\"Tab\"",
        ),
        (
            "press_key with a letter",
            "op.prepare press_key",
            ToExt,
            "\"ArrowDown\"",
            "\"a\"",
        ),
        (
            "press_key with modifiers",
            "op.prepare press_key",
            ToExt,
            "{\"key\":\"ArrowDown\",\"element\":null}",
            "{\"key\":\"ArrowDown\",\"element\":null,\"modifiers\":[\"Control\"]}",
        ),
        (
            "two actions in one prepare",
            "op.prepare hover",
            ToExt,
            "{\"hover\":{\"element\":\"e9\"}}",
            "{\"hover\":{\"element\":\"e9\"},\"close_tab\":{}}",
        ),
        (
            "unknown action",
            "op.prepare hover",
            ToExt,
            "{\"hover\":",
            "{\"evaluate\":",
        ),
        (
            "close_tab as a bare string",
            "op.prepare close_tab",
            ToExt,
            "{\"close_tab\":{}}",
            "\"close_tab\"",
        ),
        (
            "click_point with an element and a point",
            "op.prepare click_point",
            ToExt,
            "{\"coordinate\"",
            "{\"element\":\"e31\",\"coordinate\"",
        ),
        (
            "click_point without a point",
            "op.prepare click_point",
            ToExt,
            "\"coordinate\":[812,433],",
            "",
        ),
        (
            "click_point with a button",
            "op.prepare click_point",
            ToExt,
            "\"click_count\":1,",
            "\"button\":\"right\",\"click_count\":1,",
        ),
        (
            "click_point count of three",
            "op.prepare click_point",
            ToExt,
            "\"click_count\":1",
            "\"click_count\":3",
        ),
        (
            "click_point with ctrl",
            "op.prepare click_point double with shift",
            ToExt,
            "[\"shift\"]",
            "[\"ctrl\"]",
        ),
        (
            "click_point with shift twice",
            "op.prepare click_point double with shift",
            ToExt,
            "[\"shift\"]",
            "[\"shift\",\"shift\"]",
        ),
        (
            "click_point at a fractional point",
            "op.prepare click_point",
            ToExt,
            "[812,433]",
            "[812.5,433]",
        ),
        (
            "click_point at a negative point",
            "op.prepare click_point",
            ToExt,
            "[812,433]",
            "[-1,433]",
        ),
        (
            "click_point at a point of three numbers",
            "op.prepare click_point",
            ToExt,
            "[812,433]",
            "[812,433,1]",
        ),
        (
            "type_focus on an element",
            "op.prepare type_focus",
            ToExt,
            "{\"text\"",
            "{\"element\":\"e40\",\"text\"",
        ),
        (
            "type_focus replacing",
            "op.prepare type_focus",
            ToExt,
            "\"}}",
            "\",\"replace\":true}}",
        ),
        (
            "type_focus of an empty text",
            "op.prepare type_focus",
            ToExt,
            "\"text\":\"Jan\\tKowalski\\t1200\\nŁódź\"",
            "\"text\":\"\"",
        ),
        (
            "press_chord outside the list",
            "op.prepare press_chord",
            ToExt,
            "\"Ctrl+B\"",
            "\"Ctrl+V\"",
        ),
        (
            "press_chord with alt",
            "op.prepare press_chord",
            ToExt,
            "\"Ctrl+B\"",
            "\"Alt+F4\"",
        ),
        (
            "press_chord with editing commands",
            "op.prepare press_chord",
            ToExt,
            "\"repeat\":1",
            "\"repeat\":1,\"commands\":[\"bold\"]",
        ),
        (
            "press_chord repeated zero times",
            "op.prepare press_chord",
            ToExt,
            "\"repeat\":1",
            "\"repeat\":0",
        ),
        (
            "press_chord repeated 101 times",
            "op.prepare press_chord repeated",
            ToExt,
            "\"repeat\":100",
            "\"repeat\":101",
        ),
        (
            "press_key with a chord",
            "op.prepare press_key",
            ToExt,
            "\"ArrowDown\"",
            "\"Ctrl+B\"",
        ),
        (
            "scroll at a point of the screenshot op",
            "op.call screenshot of a region",
            ToExt,
            "\"region\":[700,380,920,480]",
            "\"coordinate\":[700,380]",
        ),
        (
            "screenshot region ending left of its start",
            "op.call screenshot of a region",
            ToExt,
            "[700,380,920,480]",
            "[920,380,700,480]",
        ),
        (
            "screenshot region without height",
            "op.call screenshot of a region",
            ToExt,
            "[700,380,920,480]",
            "[700,380,920,380]",
        ),
        (
            "screenshot region of null",
            "op.call screenshot of a region",
            ToExt,
            "[700,380,920,480]",
            "null",
        ),
        (
            "region on a scroll",
            "op.call scroll at a point",
            ToExt,
            "\"coordinate\":[812,433]",
            "\"region\":[0,0,1,1]",
        ),
        (
            "screenshot frame origins over the limit",
            "op.result screenshot with frame origins",
            ToDesktop,
            "\"frame_origins\":[\"https://euc-excel.officeapps.live.com\"]",
            too_many_frame_origins.as_str(),
        ),
        (
            "control state over the limit",
            "op.result click on a checkbox",
            ToDesktop,
            "\"before\":[\"unchecked\"]",
            "\"before\":[\"unchecked\",\"expanded\",\"collapsed\"]",
        ),
        (
            "unknown control state",
            "op.result click on a checkbox",
            ToDesktop,
            "\"after\":[\"checked\"]",
            "\"after\":[\"on\"]",
        ),
        (
            "control of null on a click result",
            "op.result click on a checkbox",
            ToDesktop,
            "\"control\":{\"before\":[\"unchecked\"],\"after\":[\"checked\"]}",
            "\"control\":null",
        ),
        (
            "step field of null",
            "op.prepared user step with its field",
            ToDesktop,
            "\"step_field\":\"Password\"",
            "\"step_field\":null",
        ),
        (
            "frame origin of null on a point result",
            "op.result click_point",
            ToDesktop,
            "\"frame_origin\":\"https://euc-excel.officeapps.live.com\"",
            "\"frame_origin\":null",
        ),
        (
            "screenshots.request with a tab",
            "event screenshots.request",
            ToDesktop,
            "\"tab\":null",
            "\"tab\":\"t1\"",
        ),
        (
            "screenshots.request without an origin",
            "event screenshots.request",
            ToDesktop,
            "\"origin\":\"https://euc-excel.officeapps.live.com\"",
            "\"origin\":null",
        ),
        (
            "session.pages with a wildcard site that works from screenshots",
            "session.pages with sites that work from screenshots",
            ToExt,
            "\"https://docs.google.com\"",
            "\"*.google.com\"",
        ),
        (
            "click count of three",
            "op.prepare click",
            ToExt,
            "\"click_count\":1",
            "\"click_count\":3",
        ),
        (
            "middle button",
            "op.prepare click",
            ToExt,
            "\"left\"",
            "\"middle\"",
        ),
        (
            "typing an empty text",
            "op.prepare type",
            ToExt,
            "\"text\":\"Gotowe, PR #12\"",
            "\"text\":\"\"",
        ),
        (
            "typing without the replace switch",
            "op.prepare type",
            ToExt,
            ",\"replace\":false",
            "",
        ),
        (
            "press_key without the element",
            "op.prepare press_key",
            ToExt,
            ",\"element\":null",
            "",
        ),
        (
            "press_key on a malformed element",
            "op.prepare press_key on an element",
            ToExt,
            "\"e42\"",
            "\"#e42\"",
        ),
        (
            "key target with a role that is not a word",
            "op.result press_key",
            ToDesktop,
            "\"textbox\"",
            "\"text box\"",
        ),
        (
            "wait for a time and a text",
            "op.prepare wait for a time",
            ToExt,
            "\"text\":null",
            "\"text\":\"Saved\"",
        ),
        (
            "wait for no navigation",
            "op.prepare wait for a navigation",
            ToExt,
            "\"navigation\":true",
            "\"navigation\":false",
        ),
        (
            "wait over a minute",
            "op.prepare wait for a time",
            ToExt,
            "\"ms\":2000",
            "\"ms\":60001",
        ),
        (
            "prompt text on a dismissed dialog",
            "op.prepare dialog_respond without a prompt",
            ToExt,
            "\"prompt_text\":null",
            "\"prompt_text\":\"x\"",
        ),
        (
            "upload path with a newline",
            "op.prepare upload",
            ToExt,
            "/docs/raport.pdf",
            "/docs/\\nraport.pdf",
        ),
        (
            "navigate with a url and a history step",
            "op.prepare navigate back",
            ToExt,
            "\"url\":null",
            "\"url\":\"https://example.com/\"",
        ),
        (
            "unknown history step",
            "op.prepare navigate back",
            ToExt,
            "\"back\"",
            "\"home\"",
        ),
        (
            "prepare without a ttl",
            "op.prepare hover",
            ToExt,
            ",\"ttl_ms\":600000",
            "",
        ),
        (
            "prepare ttl of zero",
            "op.prepare hover",
            ToExt,
            "\"ttl_ms\":600000",
            "\"ttl_ms\":0",
        ),
        (
            "prepare ttl over ten minutes",
            "op.prepare hover",
            ToExt,
            "\"ttl_ms\":600000",
            "\"ttl_ms\":600001",
        ),
        (
            "prepared with a report and an error",
            "op.prepared",
            ToDesktop,
            "\"error\":null",
            "\"error\":\"STALE_REF\"",
        ),
        (
            "prepared without a report or an error",
            "op.prepared error",
            ToDesktop,
            "\"error\":\"STALE_REF\"",
            "\"error\":null",
        ),
        (
            "unknown user step",
            "op.prepared user step",
            ToDesktop,
            "\"password\"",
            "\"pin\"",
        ),
        (
            "unknown action kind",
            "op.prepared",
            ToDesktop,
            "\"submit\"",
            "\"pay\"",
        ),
        (
            "report origin with a path",
            "op.prepared",
            ToDesktop,
            "\"https://frame.example\"",
            "\"https://frame.example/admin\"",
        ),
        (
            "short action digest",
            "op.commit",
            ToExt,
            "\"action_digest\":\"",
            "\"action_digest\":\"AA",
        ),
        (
            "unknown consent answer",
            "consent.answer",
            ToDesktop,
            "\"once\"",
            "\"always\"",
        ),
        (
            "consent answer without a digest",
            "consent.answer",
            ToDesktop,
            "\"action_digest\"",
            "\"digest\"",
        ),
        (
            "consent request without task_allowed",
            "consent.request",
            ToExt,
            ",\"task_allowed\":true",
            "",
        ),
        (
            "consent.pending without a tab",
            "event consent.pending",
            ToDesktop,
            "\"tab\":\"t1\"",
            "\"tab\":null",
        ),
        (
            "action.started with an origin",
            "event action.started",
            ToDesktop,
            "\"origin\":null",
            "\"origin\":\"https://example.com\"",
        ),
        (
            "consent.pending with a blocker",
            "event consent.pending",
            ToDesktop,
            "\"blocker\":null",
            "\"blocker\":\"nngceckbapebfimnlniiiahkandclblb\"",
        ),
        (
            "action.started with a blocker",
            "event action.started",
            ToDesktop,
            "\"blocker\":null",
            "\"blocker\":\"nngceckbapebfimnlniiiahkandclblb\"",
        ),
        (
            "extra key in op.prepare",
            "op.prepare hover",
            ToExt,
            "{\"prepare_id\"",
            "{\"extra\":1,\"prepare_id\"",
        ),
        (
            "extra key in the prepared report",
            "op.prepared",
            ToDesktop,
            "\"kind\":",
            "\"extra\":1,\"kind\":",
        ),
        (
            "extra key in op.commit",
            "op.commit",
            ToExt,
            "{\"prepare_id\"",
            "{\"extra\":1,\"prepare_id\"",
        ),
        (
            "extra key in session.pages",
            "session.pages",
            ToExt,
            "{\"sensitive_pages\"",
            "{\"extra\":1,\"sensitive_pages\"",
        ),
        (
            "extra key in session.stop",
            "session.stop",
            ToExt,
            "{}",
            "{\"extra\":1}",
        ),
        (
            "extra key in site.request",
            "site.request",
            ToExt,
            "{\"origin\"",
            "{\"extra\":1,\"origin\"",
        ),
        (
            "site.request with an address instead of an origin",
            "site.request",
            ToExt,
            "homeassistant.local:8123\"",
            "homeassistant.local:8123/lovelace\"",
        ),
        (
            "extra key in op.cancel",
            "op.cancel",
            ToExt,
            "{\"prepare_id\"",
            "{\"extra\":1,\"prepare_id\"",
        ),
        (
            "extra key in consent.request",
            "consent.request",
            ToExt,
            "{\"consent_id\"",
            "{\"extra\":1,\"consent_id\"",
        ),
        (
            "extra key in consent.answer",
            "consent.answer",
            ToDesktop,
            "{\"consent_id\"",
            "{\"extra\":1,\"consent_id\"",
        ),
        (
            "extra key in an action result",
            "op.result action",
            ToDesktop,
            "\"effect\":",
            "\"extra\":1,\"effect\":",
        ),
        (
            "upload of a relative path",
            "op.prepare upload",
            ToExt,
            "\"/Users/a/project/docs/raport.pdf\"",
            "\"docs/raport.pdf\"",
        ),
        (
            "upload path with a parent segment",
            "op.prepare upload",
            ToExt,
            "/project/docs/raport.pdf",
            "/project/../../b/.ssh/id_rsa",
        ),
        (
            "upload file over the byte limit",
            "op.prepare upload",
            ToExt,
            "\"bytes\":52311",
            "\"bytes\":10485761",
        ),
        (
            "action result with an unknown effect",
            "op.result action",
            ToDesktop,
            "\"navigated\"",
            "\"downloaded\"",
        ),
        (
            "wait result with met as text",
            "op.result wait",
            ToDesktop,
            "\"met\":true",
            "\"met\":\"true\"",
        ),
    ];
    let mut protocol_cases: Vec<Value> = act_cases
        .iter()
        .map(|(name, valid_name, direction, from, to)| {
            invalid(
                name,
                *direction,
                Some(key_name(*direction)),
                vec![changed(valid_name, *direction, from, to)],
                ErrorCode::BadFrame,
            )
        })
        .collect();
    let prepare_from_extension = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "op.prepare hover")).unwrap();
        resend(
            ToDesktop,
            &d.keys,
            "op.prepare",
            parsed["body"].as_str().unwrap(),
        )
    };
    let upload_with = |files: Value| {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "op.prepare upload")).unwrap();
        let mut body: Value = serde_json::from_str(parsed["body"].as_str().unwrap()).unwrap();
        body["action"]["upload"]["files"] = files;
        resend(ToExt, &d.keys, "op.prepare", &body.to_string())
    };
    let half = MAX_UPLOAD_BYTES / 2;
    for (name, files) in [
        ("upload without files", json!([])),
        (
            "upload from a network path",
            json!([{"path": "\\\\wsl.localhost\\Ubuntu\\home\\a\\x.txt", "bytes": 1}]),
        ),
        (
            "upload from a network path with forward slashes",
            json!([{"path": "//fileserver/share/x.txt", "bytes": 1}]),
        ),
        (
            "upload from a network path with mixed slashes",
            json!([{"path": "/\\fileserver\\share\\x.txt", "bytes": 1}]),
        ),
        (
            "upload over the byte limit in total",
            json!([{"path": "/a", "bytes": half}, {"path": "/b", "bytes": MAX_UPLOAD_BYTES - half + 1}]),
        ),
    ] {
        protocol_cases.push(invalid(
            name,
            ToExt,
            Some("k_d2e"),
            vec![upload_with(files)],
            ErrorCode::BadFrame,
        ));
    }
    let prepare_without_session = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "op.prepare hover")).unwrap();
        sign(
            ToExt,
            &d.keys,
            "op.prepare",
            parsed["body"].as_str().unwrap(),
            None,
        )
    };
    let pages_with = |patterns: Value| {
        let mut body: Value = serde_json::from_str(
            serde_json::from_str::<Value>(&frame_of(valid, "session.pages")).unwrap()["body"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        body["sensitive_pages"] = patterns;
        resend(ToExt, &d.keys, "session.pages", &body.to_string())
    };
    for (name, patterns) in [
        (
            "too many sensitive pages",
            json!(vec!["a.example/x"; MAX_SESSION_SENSITIVE_PAGES + 1]),
        ),
        (
            "sensitive page with a scheme",
            json!(["https://a.example/x"]),
        ),
        ("sensitive page with a port", json!(["a.example:8443/x"])),
        ("sensitive page with a query", json!(["a.example/x?tab=1"])),
        ("sensitive page in capitals", json!(["A.example/x"])),
        ("sensitive page without a host", json!(["/x"])),
        (
            "sensitive page over the length limit",
            json!([format!(
                "a.example/{}",
                "x".repeat(MAX_PAGE_PATTERN_CHARS - 9)
            )]),
        ),
    ] {
        protocol_cases.push(invalid(
            name,
            ToExt,
            Some("k_d2e"),
            vec![pages_with(patterns)],
            ErrorCode::BadFrame,
        ));
    }
    let pages_without_session = {
        let parsed: Value = serde_json::from_str(&frame_of(valid, "session.pages")).unwrap();
        sign(
            ToExt,
            &d.keys,
            "session.pages",
            parsed["body"].as_str().unwrap(),
            None,
        )
    };
    protocol_cases.push(invalid(
        "session.pages without a session",
        ToExt,
        Some("k_d2e"),
        vec![pages_without_session],
        ErrorCode::BadFrame,
    ));
    let stop_without_session = sign(ToExt, &d.keys, "session.stop", "{}", None);
    protocol_cases.push(invalid(
        "session.stop without a session",
        ToExt,
        Some("k_d2e"),
        vec![stop_without_session],
        ErrorCode::BadFrame,
    ));
    let stop_from_the_extension = sign(ToDesktop, &d.keys, "session.stop", "{}", Some("s1"));
    protocol_cases.push(invalid(
        "session.stop from the extension",
        ToDesktop,
        Some("k_e2d"),
        vec![stop_from_the_extension],
        ErrorCode::BadFrame,
    ));
    let site_request = "{\"origin\":\"http://homeassistant.local:8123\"}";
    let site_request_without_session = sign(ToExt, &d.keys, "site.request", site_request, None);
    protocol_cases.push(invalid(
        "site.request without a session",
        ToExt,
        Some("k_d2e"),
        vec![site_request_without_session],
        ErrorCode::BadFrame,
    ));
    let site_request_from_the_extension =
        sign(ToDesktop, &d.keys, "site.request", site_request, Some("s1"));
    protocol_cases.push(invalid(
        "site.request from the extension",
        ToDesktop,
        Some("k_e2d"),
        vec![site_request_from_the_extension],
        ErrorCode::BadFrame,
    ));
    protocol_cases.push(invalid(
        "op.prepare without a session",
        ToExt,
        Some("k_d2e"),
        vec![prepare_without_session],
        ErrorCode::BadFrame,
    ));
    protocol_cases.push(invalid(
        "op.prepare from the extension",
        ToDesktop,
        Some("k_e2d"),
        vec![prepare_from_extension],
        ErrorCode::BadFrame,
    ));
    protocol_cases.extend(vec![
        invalid(
            "list_tabs with a cursor",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call list_tabs",
                ToExt,
                "\"cursor\":null",
                "\"cursor\":0",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "screenshot with a cursor",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call screenshot",
                ToExt,
                "\"cursor\":null",
                "\"cursor\":0",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "read_page text over 48000 characters",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "op.result read_page",
                ToDesktop,
                "\"text\":\"Example Domain\"",
                &format!("\"text\":\"{}\"", "a".repeat(MAX_PAGE_TEXT_CHARS + 1)),
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "more than 64 skipped frames",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "op.result read_page",
                ToDesktop,
                "\"skipped_frames\":[]",
                &too_many_skipped,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "more than 64 frame origins",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "op.result read_page in an act session with frame origins",
                ToDesktop,
                "\"frame_origins\":[\"https://euc-excel.officeapps.live.com\"]",
                &too_many_frame_origins,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "screenshot image that is not a JPEG",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "op.result screenshot",
                ToDesktop,
                &format!("\"image\":\"{}\"", tiny_jpeg().as_str()),
                "\"image\":\"iVBORw0KGgo\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "navigate with both a link and a url",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call navigate to a link",
                ToExt,
                "\"url\":null",
                "\"url\":\"https://example.com/\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "site.denied with a tab",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "event site.denied",
                ToDesktop,
                "\"tab\":null",
                "\"tab\":\"t1\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "new_site on a navigate to a link",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call navigate to a link",
                ToExt,
                "\"direction\":null",
                "\"direction\":null,\"new_site\":true",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "new_site that is not a boolean",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call navigate to an address on a new site",
                ToExt,
                "\"new_site\":true",
                "\"new_site\":\"yes\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "link ref with a leading zero",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "op.call open_tab",
                ToExt,
                "\"link\":\"e12\"",
                "\"link\":\"e012\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "site with the default port",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "session.open",
                ToExt,
                "\"https://example.com\"",
                "\"https://example.com:443\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown sites mode",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "session.policy",
                ToExt,
                "\"mode\":\"ask\"",
                "\"mode\":\"always\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown consent mode",
            ToExt,
            Some("k_d2e"),
            vec![changed(
                "session.policy",
                ToExt,
                "\"consent\":\"relaxed\"",
                "\"consent\":\"careful\"",
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "session open without a consent mode",
            ToExt,
            Some("k_d2e"),
            vec![changed("session.open", ToExt, ",\"consent\":\"ask\"", "")],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown skip reason",
            ToDesktop,
            Some("k_e2d"),
            vec![changed(
                "op.result read_page with a cursor and skipped frames",
                ToDesktop,
                "\"reason\":\"unavailable\"",
                "\"reason\":\"hidden\"",
            )],
            ErrorCode::BadFrame,
        ),
    ]);
    let mut cases = vec![
        invalid(
            "unknown envelope key",
            ToExt,
            None,
            vec![error_frame.replacen("{\"v\":1,", "{\"v\":1,\"ts\":0,", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "missing envelope key",
            ToExt,
            None,
            vec![error_frame.replacen("\"re\":null,", "", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "duplicate envelope key",
            ToExt,
            None,
            vec![error_frame.replacen("{\"v\":1,", "{\"v\":1,\"v\":1,", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown body key",
            ToExt,
            None,
            vec![error_frame.replacen(
                "{\\\"code\\\":",
                "{\\\"message\\\":\\\"x\\\",\\\"code\\\":",
                1,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "duplicate body key",
            ToExt,
            None,
            vec![error_frame.replacen(
                "{\\\"code\\\":\\\"PAIRING_NOT_STARTED\\\"",
                "{\\\"code\\\":\\\"BAD_MAC\\\",\\\"code\\\":\\\"PAIRING_NOT_STARTED\\\"",
                1,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "duplicate key in a nested body object",
            ToDesktop,
            None,
            vec![ext_hello.replacen(
                "{\\\"managed\\\":false}",
                "{\\\"managed\\\":false,\\\"managed\\\":true}",
                1,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown type",
            ToExt,
            None,
            vec![error_frame.replacen("\"type\":\"error\"", "\"type\":\"error.v2\"", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown error code",
            ToExt,
            None,
            vec![error_frame.replacen("PAIRING_NOT_STARTED", "NOT_A_CODE", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "type in the wrong direction",
            ToDesktop,
            None,
            vec![error_frame.replacen("\"type\":\"error\"", "\"type\":\"pair.offer\"", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "id outside the charset",
            ToExt,
            None,
            vec![error_frame.replacen("\"id\":\"f1\"", "\"id\":\"f.1\"", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "duplicate id",
            ToDesktop,
            None,
            vec![bye.clone(), bye.clone()],
            ErrorCode::BadFrame,
        ),
        invalid(
            "body that is not JSON",
            ToExt,
            None,
            vec![error_frame.replacen("\"body\":\"{", "\"body\":\"[{", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "padded base64url",
            ToDesktop,
            None,
            vec![auth_hello.replacen(
                "\\\"pairing_id\\\":\\\"WlpaWlpaWlpaWlpaWlpaWg\\\"",
                "\\\"pairing_id\\\":\\\"WlpaWlpaWlpaWlpaWlpaWg==\\\"",
                1,
            )],
            ErrorCode::BadFrame,
        ),
        invalid(
            "hello whose v is not protocol_max",
            ToDesktop,
            None,
            vec![ext_hello.replacen("{\"v\":1,", "{\"v\":2,", 1)],
            ErrorCode::BadFrame,
        ),
        invalid(
            "op.result with both result and error",
            ToDesktop,
            Some("k_e2d"),
            vec![both_set],
            ErrorCode::BadFrame,
        ),
        invalid(
            "session.request without a project label",
            ToDesktop,
            Some("k_e2d"),
            vec![session_request_without_project],
            ErrorCode::BadFrame,
        ),
        invalid(
            "listed tab title over 512 characters",
            ToDesktop,
            Some("k_e2d"),
            vec![listed_title_too_long],
            ErrorCode::BadFrame,
        ),
        invalid(
            "event title over 512 characters",
            ToDesktop,
            Some("k_e2d"),
            vec![event_title_too_long],
            ErrorCode::BadFrame,
        ),
        invalid(
            "event blocker that is not an extension id",
            ToDesktop,
            Some("k_e2d"),
            vec![blocker_not_an_extension_id],
            ErrorCode::BadFrame,
        ),
        invalid(
            "event without the blocker key",
            ToDesktop,
            Some("k_e2d"),
            vec![event_without_blocker],
            ErrorCode::BadFrame,
        ),
        invalid(
            "unknown session.close reason",
            ToDesktop,
            Some("k_e2d"),
            vec![unknown_close_reason],
            ErrorCode::BadFrame,
        ),
        invalid(
            "mac before authentication",
            ToExt,
            None,
            vec![op_call.clone()],
            ErrorCode::BadMac,
        ),
        invalid(
            "bad MAC",
            ToExt,
            Some("k_d2e"),
            vec![flipped_mac],
            ErrorCode::BadMac,
        ),
        invalid(
            "wrong seq",
            ToExt,
            Some("k_d2e"),
            vec![wrong_seq],
            ErrorCode::BadMac,
        ),
        invalid(
            "missing seq after authentication",
            ToExt,
            Some("k_d2e"),
            vec![error_frame.clone()],
            ErrorCode::BadMac,
        ),
        invalid(
            "reflected frame",
            ToDesktop,
            Some("k_e2d"),
            vec![reflected],
            ErrorCode::BadMac,
        ),
        invalid(
            "changed session under the MAC",
            ToExt,
            Some("k_d2e"),
            vec![session_close.replacen("\"session\":\"s1\"", "\"session\":\"s2\"", 1)],
            ErrorCode::BadMac,
        ),
    ];
    for (direction, limit) in [
        (ToExt, MAX_FRAME_TO_EXTENSION),
        (ToDesktop, MAX_FRAME_TO_DESKTOP),
    ] {
        let mut case = invalid(
            "frame over the limit",
            direction,
            None,
            vec![if direction == ToExt {
                error_frame.clone()
            } else {
                bye.clone()
            }],
            ErrorCode::FrameTooLarge,
        );
        case["pad_to_bytes"] = json!(limit + 1);
        cases.push(case);
    }
    cases.extend(protocol_cases);
    cases
}

fn resend(direction: Direction, keys: &SessionKeys, frame_type: &str, body_text: &str) -> String {
    sign(direction, keys, frame_type, body_text, Some("s1"))
}

fn sign(
    direction: Direction,
    keys: &SessionKeys,
    frame_type: &str,
    body_text: &str,
    session: Option<&str>,
) -> String {
    let key = match direction {
        Direction::DesktopToExtension => &keys.desktop_to_extension,
        Direction::ExtensionToDesktop => &keys.extension_to_desktop,
    };
    let mut input = b"speedwave-browser-frame-v1".to_vec();
    for part in [
        "1",
        frame_type,
        "f1",
        "",
        "0",
        session.unwrap_or(""),
        body_text,
    ] {
        input.extend_from_slice(&u32::try_from(part.len()).unwrap().to_be_bytes());
        input.extend_from_slice(part.as_bytes());
    }
    let mac = hmac_sha256(key.as_bytes(), &input);
    serde_json::to_string(&json!({
        "v": 1, "type": frame_type, "id": "f1", "re": null, "seq": 0, "session": session,
        "body": body_text, "mac": base64url(&mac),
    }))
    .unwrap()
}

fn hmac_sha256(key: &[u8; 32], data: &[u8]) -> [u8; 32] {
    use hmac::{KeyInit, Mac};
    let mut mac = <hmac::Hmac<sha2::Sha256> as KeyInit>::new_from_slice(key).unwrap();
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn pretty(value: &Value) -> String {
    format!("{}\n", serde_json::to_string_pretty(value).unwrap())
}

fn check_generated(relative: &str, content: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(relative);
    if std::env::var_os(REGENERATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == content,
        "{relative} differs from what the types produce; regenerate it with \
         `{REGENERATE_ENV}=1 cargo test -p speedwave-browser-protocol --test generated` and commit it"
    );
}

#[test]
fn the_schema_file_is_current() {
    check_generated(
        "schema/browser-protocol-v1.schema.json",
        &pretty(&protocol_schema()),
    );
}

#[test]
fn the_fixture_files_are_current() {
    let v = vector();
    let d = derive(&v);
    let valid = valid_frames(&v, &d);
    let invalid = invalid_frames(&valid, &d);
    check_generated("fixtures/crypto-v1.json", &pretty(&crypto_vector(&v, &d)));
    check_generated("fixtures/frames-valid.json", &pretty(&Value::Array(valid)));
    check_generated(
        "fixtures/frames-invalid.json",
        &pretty(&Value::Array(invalid)),
    );
    check_generated("fixtures/sites-v1.json", &pretty(&sites_vector()));
    check_generated(
        "fixtures/action-digest-v1.json",
        &pretty(&action_digest_vector()),
    );
    check_generated(
        "fixtures/field-steps-v1.json",
        &pretty(&field_steps_vector()),
    );
}

#[test]
fn no_frame_in_the_fixtures_carries_a_secret() {
    let v = vector();
    let d = derive(&v);
    let valid = valid_frames(&v, &d);
    let invalid = invalid_frames(&valid, &d);
    let mut frames: Vec<String> = d.hellos.to_vec();
    frames.extend(
        valid
            .iter()
            .map(|f| f["frame"].as_str().unwrap().to_string()),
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
    let crypto = crypto_vector(&v, &d);
    frames.push(crypto["mac_frame"]["frame"].as_str().unwrap().to_string());
    for (name, secret) in [
        ("K", d.k),
        ("Z", d.z),
        ("ext scalar", v.ext_scalar),
        ("desktop scalar", v.desktop_scalar),
        ("k_d2e", *d.keys.desktop_to_extension.as_bytes()),
        ("k_e2d", *d.keys.extension_to_desktop.as_bytes()),
    ] {
        for form in [base64url(&secret), hex(&secret)] {
            for frame in &frames {
                assert!(!frame.contains(&form), "{name} appears in a frame");
            }
        }
    }
}

#[test]
fn the_vector_shows_the_same_code_on_both_sides() {
    let v = vector();
    let d = derive(&v);
    let ext_z = v.ext.shared_secret(&v.desktop.public_key()).unwrap();
    assert_eq!(ext_z.as_bytes(), &d.z);
    assert_eq!(d.code.len(), 6);
}
