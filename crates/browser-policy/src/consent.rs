use std::collections::BTreeMap;
use std::mem;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use speedwave_browser_protocol::{
    ActionArgs, ActionKind, ConsentAnswer, ConsentId, Digest, Key, NavigateArgs, Origin, PrepareId,
    PreparedReport, TabRef, UserStep,
};
use url::Url;

use crate::policy::{is_start_address, ProjectPolicy};
use crate::session::Session;
use crate::settings::{BrowserLevel, ConsentMode};

const TASK_CONSENT: Duration = Duration::from_secs(30 * 60);
const CLI_TASK_CONSENT: Duration = Duration::from_secs(15 * 60);
const CONSENT_WAIT: Duration = Duration::from_secs(10 * 60);

/// Where the decision on an action came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentSource {
    /// A consent for this action.
    Once,
    /// A consent for the site until the task ends.
    Task,
    /// A trusted site.
    Trusted,
    /// Relaxed consent mode.
    Relaxed,
    /// A step the person takes.
    UserStep,
    /// The person refused.
    Denied,
}

/// Who called the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    /// Desktop chat.
    Desktop,
    /// CLI session.
    Cli,
}

/// A prepared action and what it is decided against.
#[derive(Debug, Clone, Copy)]
pub struct ActionCheck<'a> {
    /// Tab.
    pub tab: &'a TabRef,
    /// Action.
    pub action: &'a ActionArgs,
    /// Classification report.
    pub report: &'a PreparedReport,
    /// Browser policy.
    pub policy: &'a ProjectPolicy,
    /// Session.
    pub session: &'a Session,
    /// The project has a PII policy.
    pub pii_policy_active: bool,
    /// Caller.
    pub caller: Caller,
}

/// What happens to a prepared action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionVerdict {
    /// Commit it.
    Commit(Option<ConsentSource>),
    /// Ask the person.
    Ask(ConsentAsk),
    /// A request for it is open.
    Pending(ConsentId),
    /// The person takes this step.
    UserStep(UserStep),
}

/// A consent the person is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentAsk {
    digest: Digest,
    task_origin: Option<Origin>,
    full_address: bool,
    caller: Caller,
}

/// Why an answer is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerRefused {
    /// No open request has the id.
    Unknown,
    /// The request is for another action.
    OtherAction,
    /// The answer was not offered.
    NotOffered,
    /// The request expired.
    Expired,
}

/// Prepared actions and consents of one project.
#[derive(Debug, Clone, Default)]
pub struct ProjectConsents {
    tabs: BTreeMap<TabRef, TabAction>,
    task: BTreeMap<Origin, Instant>,
}

#[derive(Debug, Clone)]
struct TabAction {
    prepare_id: PrepareId,
    digest: Digest,
    request: Option<Request>,
    once_until: Option<Instant>,
}

#[derive(Debug, Clone)]
struct Request {
    id: ConsentId,
    ask: ConsentAsk,
    deadline: Instant,
}

enum Requirement {
    Free(Option<ConsentSource>),
    Consent {
        task_origin: Option<Origin>,
        full_address: bool,
    },
    UserStep(UserStep),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Category {
    Free,
    Click,
    Change,
}

enum Address {
    NotBuilt,
    Built(Origin),
    Unparsable,
}

impl ConsentAsk {
    /// Whether the task answer is offered.
    pub fn task_allowed(&self) -> bool {
        self.task_origin.is_some()
    }

    /// Whether the request shows the whole address.
    pub fn full_address(&self) -> bool {
        self.full_address
    }
}

impl ProjectConsents {
    /// Records a prepared action.
    pub fn prepare(
        &mut self,
        tab: &TabRef,
        prepare_id: PrepareId,
        digest: Digest,
    ) -> Vec<PrepareId> {
        let replaced = match self.tabs.get_mut(tab) {
            Some(held) if held.digest == digest => {
                Some(mem::replace(&mut held.prepare_id, prepare_id.clone()))
            }
            _ => self
                .tabs
                .insert(
                    tab.clone(),
                    TabAction {
                        prepare_id: prepare_id.clone(),
                        digest,
                        request: None,
                        once_until: None,
                    },
                )
                .map(|old| old.prepare_id),
        };
        replaced
            .into_iter()
            .filter(|old| *old != prepare_id)
            .collect()
    }

    /// Decides a prepared action.
    pub fn decide(&mut self, check: &ActionCheck<'_>, now: Instant) -> ActionVerdict {
        self.task.retain(|_, until| *until > now);
        let (task_origin, full_address) = match requirement(check) {
            Requirement::UserStep(step) => return ActionVerdict::UserStep(step),
            Requirement::Free(source) => return ActionVerdict::Commit(source),
            Requirement::Consent {
                task_origin,
                full_address,
            } => (task_origin, full_address),
        };
        let digest = &check.report.action_digest;
        if let Some(held) = self.held(check.tab, digest) {
            if held.once_until.take().is_some_and(|until| until > now) {
                return ActionVerdict::Commit(Some(ConsentSource::Once));
            }
        }
        if task_origin
            .as_ref()
            .is_some_and(|origin| self.task.contains_key(origin))
        {
            return ActionVerdict::Commit(Some(ConsentSource::Task));
        }
        if let Some(id) = self
            .held(check.tab, digest)
            .and_then(|held| held.live_request(now))
        {
            return ActionVerdict::Pending(id.clone());
        }
        ActionVerdict::Ask(ConsentAsk {
            digest: *digest,
            task_origin,
            full_address,
            caller: check.caller,
        })
    }

    /// Opens a consent request.
    pub fn request(
        &mut self,
        tab: &TabRef,
        consent_id: ConsentId,
        ask: ConsentAsk,
        now: Instant,
    ) -> bool {
        let Some(held) = self.held(tab, &ask.digest) else {
            return false;
        };
        if held.live_request(now).is_some() {
            return false;
        }
        held.request = Some(Request {
            id: consent_id,
            ask,
            deadline: now + CONSENT_WAIT,
        });
        true
    }

    /// Applies an answer.
    pub fn answer(
        &mut self,
        consent_id: &ConsentId,
        digest: &Digest,
        answer: ConsentAnswer,
        now: Instant,
    ) -> Result<ConsentSource, AnswerRefused> {
        let held = self
            .tabs
            .values_mut()
            .find(|held| held.request.as_ref().is_some_and(|r| r.id == *consent_id))
            .ok_or(AnswerRefused::Unknown)?;
        let request = held.request.take().ok_or(AnswerRefused::Unknown)?;
        if request.deadline <= now {
            return Err(AnswerRefused::Expired);
        }
        if request.ask.digest != *digest {
            held.request = Some(request);
            return Err(AnswerRefused::OtherAction);
        }
        match (answer, request.ask.task_origin.clone()) {
            (ConsentAnswer::Deny, _) => Ok(ConsentSource::Denied),
            (ConsentAnswer::Once, _) => {
                held.once_until = Some(request.deadline);
                Ok(ConsentSource::Once)
            }
            (ConsentAnswer::Task, Some(origin)) => {
                self.task
                    .insert(origin, now + request.ask.caller.task_length());
                Ok(ConsentSource::Task)
            }
            (ConsentAnswer::Task, None) => {
                held.request = Some(request);
                Err(AnswerRefused::NotOffered)
            }
        }
    }

    /// Drops the prepared action of a tab.
    pub fn invalidate_tab(&mut self, tab: &TabRef) -> Vec<PrepareId> {
        self.tabs
            .remove(tab)
            .map(|held| held.prepare_id)
            .into_iter()
            .collect()
    }

    /// Applies a level change.
    pub fn follow_level(&mut self, level: BrowserLevel) -> Vec<PrepareId> {
        if level == BrowserLevel::Act {
            return Vec::new();
        }
        self.task.clear();
        mem::take(&mut self.tabs)
            .into_values()
            .map(|held| held.prepare_id)
            .collect()
    }

    fn held(&mut self, tab: &TabRef, digest: &Digest) -> Option<&mut TabAction> {
        self.tabs.get_mut(tab).filter(|held| held.digest == *digest)
    }
}

impl TabAction {
    fn live_request(&mut self, now: Instant) -> Option<&ConsentId> {
        if self.request.as_ref().is_some_and(|r| r.deadline <= now) {
            self.request = None;
        }
        self.request.as_ref().map(|r| &r.id)
    }
}

impl Caller {
    fn task_length(self) -> Duration {
        match self {
            Self::Desktop => TASK_CONSENT,
            Self::Cli => CLI_TASK_CONSENT,
        }
    }
}

fn requirement(check: &ActionCheck<'_>) -> Requirement {
    let report = check.report;
    if let Some(step) = report.user_step {
        return Requirement::UserStep(step);
    }
    let once = |full_address| Requirement::Consent {
        task_origin: None,
        full_address,
    };
    let kind = effective_kind(report.kind, check.action);
    if kind == ActionKind::Delete {
        return once(false);
    }
    let address = built_address(check.action);
    let (origins, receiver) = match &address {
        Address::Unparsable => return once(true),
        Address::Built(_) if check.pii_policy_active => return once(true),
        Address::Built(origin) => (vec![origin], origin),
        Address::NotBuilt => {
            let mut origins = vec![&report.frame_origin];
            origins.extend(report.destination_origin.as_ref());
            origins.dedup();
            let receiver = report
                .destination_origin
                .as_ref()
                .unwrap_or(&report.frame_origin);
            (origins, receiver)
        }
    };
    let ask = Requirement::Consent {
        task_origin: match origins.as_slice() {
            [only] => Some((*only).clone()),
            _ => None,
        },
        full_address: false,
    };
    let category = category(kind, check);
    let carries_data = category == Category::Change || matches!(address, Address::Built(_));
    if carries_data && check.session.read_elsewhere(&[receiver]) {
        return ask;
    }
    let trusted = origins.iter().all(|origin| check.policy.trusts(origin));
    match category {
        Category::Free => Requirement::Free(None),
        _ if trusted => Requirement::Free(Some(ConsentSource::Trusted)),
        Category::Click if check.policy.consent() == ConsentMode::Relaxed => {
            Requirement::Free(Some(ConsentSource::Relaxed))
        }
        _ => ask,
    }
}

fn effective_kind(reported: ActionKind, action: &ActionArgs) -> ActionKind {
    let floor = match action {
        ActionArgs::Type(_) => ActionKind::Input,
        ActionArgs::Upload(_) => ActionKind::Upload,
        ActionArgs::Select(_) | ActionArgs::DialogRespond(_) => ActionKind::Interact,
        ActionArgs::PressKey(args) => match args.key {
            Key::Enter => ActionKind::Submit,
            Key::Backspace | Key::Delete => ActionKind::Input,
            _ => ActionKind::Interact,
        },
        ActionArgs::Click(_) | ActionArgs::Navigate(_) => ActionKind::Navigate,
        ActionArgs::Hover(_) | ActionArgs::Wait(_) | ActionArgs::CloseTab(_) => ActionKind::Read,
    };
    if rank(floor) > rank(reported) {
        floor
    } else {
        reported
    }
}

fn rank(kind: ActionKind) -> u8 {
    match kind {
        ActionKind::Read => 0,
        ActionKind::Navigate => 1,
        ActionKind::Interact => 2,
        ActionKind::Input => 3,
        ActionKind::Submit | ActionKind::Upload => 4,
        ActionKind::Delete => 5,
    }
}

fn built_address(action: &ActionArgs) -> Address {
    let ActionArgs::Navigate(NavigateArgs { url: Some(url), .. }) = action else {
        return Address::NotBuilt;
    };
    if is_start_address(url) {
        return Address::NotBuilt;
    }
    Url::parse(url.as_str())
        .ok()
        .and_then(|parsed| Origin::new(parsed.origin().ascii_serialization()).ok())
        .map_or(Address::Unparsable, Address::Built)
}

fn category(kind: ActionKind, check: &ActionCheck<'_>) -> Category {
    let by_kind = match kind {
        ActionKind::Read | ActionKind::Navigate => Category::Free,
        ActionKind::Interact => Category::Click,
        ActionKind::Input | ActionKind::Submit | ActionKind::Upload | ActionKind::Delete => {
            Category::Change
        }
    };
    let opened_by_agent = check
        .session
        .tab(check.tab)
        .is_some_and(|tab| tab.opened_by_agent);
    let floor = match check.action {
        ActionArgs::Navigate(NavigateArgs {
            history: Some(_), ..
        }) => Category::Click,
        ActionArgs::CloseTab(_) if !opened_by_agent => Category::Click,
        _ => Category::Free,
    };
    by_kind.max(floor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_browser_protocol::{
        ClickArgs, EmptyBody, HistoryStep, LinkRef, MouseButton, Op, PageUrl, PressKeyArgs,
        SessionId, TypeArgs, UploadArgs, UploadFile, WaitArgs,
    };

    use crate::settings::{BrowserSettings, SiteRule};
    use speedwave_browser_protocol::SitesMode;

    const JIRA: &str = "https://jira.example.com";
    const WIKI: &str = "https://wiki.example.com";

    fn origin(text: &str) -> Origin {
        Origin::new(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    fn tab(text: &str) -> TabRef {
        TabRef::new(text).unwrap_or_else(|e| panic!("{e}"))
    }

    fn prepare_id(text: &str) -> PrepareId {
        PrepareId::new(text).unwrap_or_else(|e| panic!("{e}"))
    }

    fn consent_id(text: &str) -> ConsentId {
        ConsentId::new(text).unwrap_or_else(|e| panic!("{e}"))
    }

    fn digest(n: u8) -> Digest {
        Digest::new([n; 32])
    }

    fn policy(consent: ConsentMode, trusted: &[&str]) -> ProjectPolicy {
        ProjectPolicy::new(
            &BrowserSettings {
                level: BrowserLevel::Act,
                sites: SitesMode::List,
                allowlist: [JIRA, WIKI]
                    .iter()
                    .map(|site| SiteRule {
                        site: (*site).into(),
                        build_urls: true,
                        trusted: trusted.contains(site),
                    })
                    .collect(),
                consent,
                ..BrowserSettings::default()
            },
            false,
        )
    }

    fn session() -> Session {
        let mut session = Session::new(
            SessionId::new("s1").unwrap_or_else(|e| panic!("{e}")),
            "demo",
        );
        session.add_tab(tab("t1"), origin(JIRA), "Jira");
        session.mark_opened_by_agent(tab("t2"), origin(JIRA));
        session.add_tab(tab("t3"), origin(WIKI), "Wiki");
        session
    }

    fn read(session: &mut Session, tab_name: &str, page: &str) {
        let anything = policy(ConsentMode::Careful, &[]);
        session.arrive(Op::ReadPage, &tab(tab_name), origin(page), &anything);
    }

    fn element() -> LinkRef {
        LinkRef::new("e1").unwrap_or_else(|e| panic!("{e}"))
    }

    fn click() -> ActionArgs {
        ActionArgs::Click(ClickArgs {
            element: element(),
            button: MouseButton::Left,
            click_count: 1,
        })
    }

    fn typing() -> ActionArgs {
        ActionArgs::Type(TypeArgs {
            element: element(),
            text: "Gotowe".into(),
        })
    }

    fn upload() -> ActionArgs {
        ActionArgs::Upload(UploadArgs {
            element: element(),
            files: vec![UploadFile {
                path: "/p/raport.pdf".into(),
                bytes: 1,
            }],
        })
    }

    fn press(key: Key) -> ActionArgs {
        ActionArgs::PressKey(PressKeyArgs { key })
    }

    fn wait() -> ActionArgs {
        ActionArgs::Wait(WaitArgs {
            ms: Some(1),
            text: None,
            navigation: None,
        })
    }

    fn navigate_url(url: &str) -> ActionArgs {
        ActionArgs::Navigate(NavigateArgs {
            url: Some(PageUrl::new(url).unwrap_or_else(|e| panic!("{e}"))),
            link: None,
            history: None,
        })
    }

    fn navigate_link() -> ActionArgs {
        ActionArgs::Navigate(NavigateArgs {
            url: None,
            link: Some(element()),
            history: None,
        })
    }

    fn back() -> ActionArgs {
        ActionArgs::Navigate(NavigateArgs {
            url: None,
            link: None,
            history: Some(HistoryStep::Back),
        })
    }

    fn report(kind: ActionKind, frame: &str, n: u8) -> PreparedReport {
        PreparedReport {
            kind,
            user_step: None,
            top_origin: origin(frame),
            frame_origin: origin(frame),
            destination_origin: None,
            basis_digest: digest(0),
            action_digest: digest(n),
        }
    }

    struct Case {
        policy: ProjectPolicy,
        session: Session,
        pii: bool,
        caller: Caller,
        consents: ProjectConsents,
        now: Instant,
    }

    impl Case {
        fn new(consent: ConsentMode, trusted: &[&str]) -> Self {
            Self {
                policy: policy(consent, trusted),
                session: session(),
                pii: false,
                caller: Caller::Desktop,
                consents: ProjectConsents::default(),
                now: Instant::now(),
            }
        }

        fn decide(
            &mut self,
            tab_name: &str,
            action: &ActionArgs,
            report: &PreparedReport,
        ) -> ActionVerdict {
            let tab = tab(tab_name);
            self.consents
                .prepare(&tab, prepare_id("p"), report.action_digest);
            let check = ActionCheck {
                tab: &tab,
                action,
                report,
                policy: &self.policy,
                session: &self.session,
                pii_policy_active: self.pii,
                caller: self.caller,
            };
            self.consents.decide(&check, self.now)
        }

        fn ask_and_answer(
            &mut self,
            action: &ActionArgs,
            report: &PreparedReport,
            answer: ConsentAnswer,
        ) -> Result<ConsentSource, AnswerRefused> {
            let ask = asked(self.decide("t1", action, report));
            assert!(self
                .consents
                .request(&tab("t1"), consent_id("c1"), ask, self.now));
            self.consents
                .answer(&consent_id("c1"), &report.action_digest, answer, self.now)
        }

        fn later(&mut self, minutes: u64) {
            self.now += Duration::from_secs(minutes * 60);
        }
    }

    fn asked(verdict: ActionVerdict) -> ConsentAsk {
        match verdict {
            ActionVerdict::Ask(ask) => ask,
            other => panic!("expected a question, got {other:?}"),
        }
    }

    fn commits(verdict: &ActionVerdict) -> Option<Option<ConsentSource>> {
        match verdict {
            ActionVerdict::Commit(source) => Some(*source),
            _ => None,
        }
    }

    #[test]
    fn careful_asks_for_a_plain_click_and_not_for_a_link_or_a_wait() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let ask = asked(case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 1)));
        assert!(ask.task_allowed());
        assert!(!ask.full_address());
        for (action, kind) in [
            (click(), ActionKind::Navigate),
            (navigate_link(), ActionKind::Navigate),
            (wait(), ActionKind::Read),
            (navigate_url(JIRA), ActionKind::Navigate),
        ] {
            assert_eq!(
                commits(&case.decide("t1", &action, &report(kind, JIRA, 2))),
                Some(None),
                "{action:?}"
            );
        }
    }

    #[test]
    fn relaxed_asks_only_for_typing_submitting_deleting_and_uploading() {
        let mut case = Case::new(ConsentMode::Relaxed, &[]);
        assert_eq!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 1))),
            Some(Some(ConsentSource::Relaxed))
        );
        for (action, kind) in [
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (click(), ActionKind::Delete),
            (upload(), ActionKind::Upload),
        ] {
            assert!(
                matches!(
                    case.decide("t1", &action, &report(kind, JIRA, 2)),
                    ActionVerdict::Ask(_)
                ),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_trusted_site_asks_only_to_delete_and_then_only_once() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        for (action, kind) in [
            (click(), ActionKind::Interact),
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (upload(), ActionKind::Upload),
        ] {
            assert_eq!(
                commits(&case.decide("t1", &action, &report(kind, JIRA, 1))),
                Some(Some(ConsentSource::Trusted)),
                "{kind:?}"
            );
        }
        let delete = asked(case.decide("t1", &click(), &report(ActionKind::Delete, JIRA, 2)));
        assert!(!delete.task_allowed());
        assert!(matches!(
            case.decide("t3", &typing(), &report(ActionKind::Input, WIKI, 3)),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_user_step_is_never_a_consent_request() {
        for (consent, trusted) in [
            (ConsentMode::Careful, &[][..]),
            (ConsentMode::Relaxed, &[JIRA][..]),
        ] {
            let mut case = Case::new(consent, trusted);
            let step = PreparedReport {
                user_step: Some(UserStep::Grant),
                ..report(ActionKind::Read, JIRA, 1)
            };
            assert_eq!(
                case.decide("t1", &click(), &step),
                ActionVerdict::UserStep(UserStep::Grant)
            );
        }
    }

    #[test]
    fn the_action_itself_sets_the_lowest_kind_the_report_can_claim() {
        let mut case = Case::new(ConsentMode::Relaxed, &[]);
        for (action, claimed) in [
            (typing(), ActionKind::Read),
            (press(Key::Enter), ActionKind::Interact),
            (press(Key::Backspace), ActionKind::Read),
            (upload(), ActionKind::Input),
        ] {
            assert!(
                matches!(
                    case.decide("t1", &action, &report(claimed, JIRA, 1)),
                    ActionVerdict::Ask(_)
                ),
                "{action:?}"
            );
        }
        let mut careful = Case::new(ConsentMode::Careful, &[]);
        assert!(matches!(
            careful.decide(
                "t1",
                &press(Key::ArrowDown),
                &report(ActionKind::Read, JIRA, 2)
            ),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn going_back_and_closing_the_person_s_tab_are_clicks() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let close = ActionArgs::CloseTab(EmptyBody {});
        assert!(matches!(
            case.decide("t1", &back(), &report(ActionKind::Navigate, JIRA, 1)),
            ActionVerdict::Ask(_)
        ));
        assert!(matches!(
            case.decide("t1", &close, &report(ActionKind::Read, JIRA, 2)),
            ActionVerdict::Ask(_)
        ));
        assert_eq!(
            commits(&case.decide("t2", &close, &report(ActionKind::Read, JIRA, 3))),
            Some(None)
        );
        let mut relaxed = Case::new(ConsentMode::Relaxed, &[]);
        assert_eq!(
            commits(&relaxed.decide("t1", &back(), &report(ActionKind::Navigate, JIRA, 1))),
            Some(Some(ConsentSource::Relaxed))
        );
    }

    #[test]
    fn a_once_consent_runs_its_action_one_time() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer(&click(), &action, ConsentAnswer::Once),
            Ok(ConsentSource::Once)
        );
        assert_eq!(
            commits(&case.decide("t1", &click(), &action)),
            Some(Some(ConsentSource::Once))
        );
        assert!(matches!(
            case.decide("t1", &click(), &action),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_once_consent_does_not_run_another_action() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let first = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer(&click(), &first, ConsentAnswer::Once),
            Ok(ConsentSource::Once)
        );
        assert!(matches!(
            case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 2)),
            ActionVerdict::Ask(_)
        ));
        assert!(
            matches!(case.decide("t1", &click(), &first), ActionVerdict::Ask(_)),
            "another action on the tab dropped the consent"
        );
        assert!(matches!(
            case.decide("t3", &click(), &report(ActionKind::Interact, WIKI, 1)),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn an_answer_must_name_the_asked_action_an_open_request_and_an_offered_answer() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        let ask = asked(case.decide("t1", &click(), &action));
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(9), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::OtherAction)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c9"), &digest(1), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Unknown)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(1), ConsentAnswer::Once, case.now),
            Ok(ConsentSource::Once)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(1), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Unknown),
            "an answered request takes no second answer"
        );

        let delete = report(ActionKind::Delete, JIRA, 2);
        let ask = asked(case.decide("t1", &click(), &delete));
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c2"), ask, case.now));
        assert_eq!(
            case.consents
                .answer(&consent_id("c2"), &digest(2), ConsentAnswer::Task, case.now),
            Err(AnswerRefused::NotOffered)
        );
    }

    #[test]
    fn a_request_and_a_once_consent_expire_after_ten_minutes() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        let ask = asked(case.decide("t1", &click(), &action));
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        case.later(10);
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(1), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Expired)
        );

        let mut late = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            late.ask_and_answer(&click(), &action, ConsentAnswer::Once),
            Ok(ConsentSource::Once)
        );
        late.later(10);
        assert!(matches!(
            late.decide("t1", &click(), &action),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_repeated_call_meets_the_open_request() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let tab1 = tab("t1");
        let action = report(ActionKind::Interact, JIRA, 1);
        case.consents.prepare(&tab1, prepare_id("p1"), digest(1));
        let check = ActionCheck {
            tab: &tab1,
            action: &click(),
            report: &action,
            policy: &case.policy,
            session: &case.session,
            pii_policy_active: false,
            caller: Caller::Desktop,
        };
        let ask = asked(case.consents.decide(&check, case.now));
        assert!(case
            .consents
            .request(&tab1, consent_id("c1"), ask, case.now));
        assert_eq!(
            case.consents.prepare(&tab1, prepare_id("p2"), digest(1)),
            [prepare_id("p1")]
        );
        assert_eq!(
            case.consents.decide(&check, case.now),
            ActionVerdict::Pending(consent_id("c1"))
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(1), ConsentAnswer::Once, case.now),
            Ok(ConsentSource::Once)
        );
        assert_eq!(
            commits(&case.consents.decide(&check, case.now)),
            Some(Some(ConsentSource::Once))
        );
    }

    #[test]
    fn another_action_on_the_tab_drops_the_prepared_one_and_its_request() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let tab1 = tab("t1");
        let action = report(ActionKind::Interact, JIRA, 1);
        case.consents.prepare(&tab1, prepare_id("p1"), digest(1));
        let ask = asked(case.decide("t1", &click(), &action));
        assert!(case
            .consents
            .request(&tab1, consent_id("c1"), ask, case.now));
        assert_eq!(
            case.consents.prepare(&tab1, prepare_id("p2"), digest(2)),
            [prepare_id("p")]
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(1), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Unknown)
        );
        assert_eq!(case.consents.invalidate_tab(&tab1), [prepare_id("p2")]);
        assert!(case.consents.invalidate_tab(&tab1).is_empty());
    }

    #[test]
    fn a_request_opens_only_for_the_action_prepared_on_the_tab() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let ask = asked(case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 1)));
        case.consents
            .prepare(&tab("t1"), prepare_id("p2"), digest(2));
        assert!(!case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
    }

    #[test]
    fn a_task_consent_covers_every_kind_but_delete_on_one_origin_for_thirty_minutes() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            case.ask_and_answer(
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(ConsentSource::Task)
        );
        for (n, (action, kind)) in [
            (click(), ActionKind::Interact),
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (upload(), ActionKind::Upload),
        ]
        .into_iter()
        .enumerate()
        {
            let n = u8::try_from(n).unwrap_or(0) + 2;
            assert_eq!(
                commits(&case.decide("t1", &action, &report(kind, JIRA, n))),
                Some(Some(ConsentSource::Task)),
                "{kind:?}"
            );
        }
        assert!(matches!(
            case.decide("t1", &click(), &report(ActionKind::Delete, JIRA, 7)),
            ActionVerdict::Ask(_)
        ));
        assert!(matches!(
            case.decide("t3", &click(), &report(ActionKind::Interact, WIKI, 8)),
            ActionVerdict::Ask(_)
        ));
        case.later(29);
        assert!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 9))).is_some()
        );
        case.later(1);
        assert!(matches!(
            case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 10)),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_task_consent_from_the_cli_lasts_fifteen_minutes() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        case.caller = Caller::Cli;
        assert_eq!(
            case.ask_and_answer(
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(ConsentSource::Task)
        );
        case.caller = Caller::Desktop;
        case.later(14);
        assert!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 2))).is_some()
        );
        case.later(1);
        assert!(matches!(
            case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 3)),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_denied_request_is_closed_and_the_next_call_asks_again() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer(&click(), &action, ConsentAnswer::Deny),
            Ok(ConsentSource::Denied)
        );
        assert!(matches!(
            case.decide("t1", &click(), &action),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn a_submit_to_another_origin_is_asked_once_and_needs_both_origins_trusted() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        let cross = PreparedReport {
            destination_origin: Some(origin(WIKI)),
            ..report(ActionKind::Submit, JIRA, 1)
        };
        let ask = asked(case.decide("t1", &click(), &cross));
        assert!(!ask.task_allowed());
        let mut both = Case::new(ConsentMode::Careful, &[JIRA, WIKI]);
        assert_eq!(
            commits(&both.decide("t1", &click(), &cross)),
            Some(Some(ConsentSource::Trusted))
        );
    }

    #[test]
    fn data_written_to_another_origin_after_a_read_needs_consent_even_on_a_trusted_site() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        read(&mut case.session, "t1", JIRA);
        assert_eq!(
            commits(&case.decide("t1", &typing(), &report(ActionKind::Input, JIRA, 1))),
            Some(Some(ConsentSource::Trusted))
        );
        read(&mut case.session, "t3", WIKI);
        for (action, kind) in [
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (upload(), ActionKind::Upload),
        ] {
            assert!(
                case.decide("t1", &action, &report(kind, JIRA, 2))
                    .is_question_with_task(),
                "{kind:?}"
            );
        }
        assert_eq!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 3))),
            Some(Some(ConsentSource::Trusted)),
            "a click carries no data"
        );
        assert_eq!(
            case.ask_and_answer(
                &typing(),
                &report(ActionKind::Input, JIRA, 4),
                ConsentAnswer::Task
            ),
            Ok(ConsentSource::Task)
        );
        assert_eq!(
            commits(&case.decide("t1", &typing(), &report(ActionKind::Input, JIRA, 5))),
            Some(Some(ConsentSource::Task))
        );
    }

    #[test]
    fn a_submit_after_reading_its_own_page_is_a_flow_to_its_destination() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA, WIKI]);
        read(&mut case.session, "t1", JIRA);
        let cross = PreparedReport {
            destination_origin: Some(origin(WIKI)),
            ..report(ActionKind::Submit, JIRA, 1)
        };
        assert!(matches!(
            case.decide("t1", &click(), &cross),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn an_address_the_agent_builds_after_reading_another_origin_needs_consent() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let search = navigate_url("https://jira.example.com/issues/?jql=text~secret");
        let nav = report(ActionKind::Navigate, WIKI, 1);
        assert_eq!(commits(&case.decide("t3", &search, &nav)), Some(None));
        read(&mut case.session, "t1", JIRA);
        assert_eq!(
            commits(&case.decide("t3", &search, &nav)),
            Some(None),
            "only the target's own content was read"
        );
        read(&mut case.session, "t3", WIKI);
        let ask = asked(case.decide("t3", &search, &nav));
        assert!(ask.task_allowed());
        assert!(!ask.full_address());
        assert_eq!(
            commits(&case.decide("t3", &navigate_url(JIRA), &nav)),
            Some(None),
            "a start address carries no data"
        );
        assert_eq!(
            commits(&case.decide("t3", &navigate_link(), &nav)),
            Some(None)
        );
    }

    #[test]
    fn with_a_pii_policy_every_built_address_is_asked_once_with_the_full_address() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        case.pii = true;
        let nav = report(ActionKind::Navigate, JIRA, 1);
        let ask = asked(case.decide(
            "t1",
            &navigate_url("https://jira.example.com/browse/ABC-1"),
            &nav,
        ));
        assert!(ask.full_address());
        assert!(!ask.task_allowed());
        assert_eq!(
            commits(&case.decide("t1", &navigate_url(JIRA), &nav)),
            Some(None)
        );
    }

    #[test]
    fn lowering_the_level_cancels_prepared_actions_and_consents() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            case.ask_and_answer(
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(ConsentSource::Task)
        );
        case.consents
            .prepare(&tab("t3"), prepare_id("p3"), digest(3));
        assert!(case.consents.follow_level(BrowserLevel::Act).is_empty());
        let mut cancelled = case.consents.follow_level(BrowserLevel::Browse);
        cancelled.sort();
        assert_eq!(cancelled, [prepare_id("p"), prepare_id("p3")]);
        assert!(matches!(
            case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 2)),
            ActionVerdict::Ask(_)
        ));
    }

    #[test]
    fn decision_sources_have_their_journal_names() {
        let names: Vec<String> = [
            ConsentSource::Once,
            ConsentSource::Task,
            ConsentSource::Trusted,
            ConsentSource::Relaxed,
            ConsentSource::UserStep,
            ConsentSource::Denied,
        ]
        .iter()
        .map(|s| serde_json::to_string(s).unwrap_or_default())
        .collect();
        assert_eq!(
            names,
            [
                r#""once""#,
                r#""task""#,
                r#""trusted""#,
                r#""relaxed""#,
                r#""user_step""#,
                r#""denied""#
            ]
        );
    }

    impl ActionVerdict {
        fn is_question_with_task(&self) -> bool {
            matches!(self, Self::Ask(ask) if ask.task_allowed())
        }
    }
}
