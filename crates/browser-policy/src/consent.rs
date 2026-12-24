use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem;
use std::time::{Duration, Instant};

use speedwave_browser_journal::DecisionSource;
use speedwave_browser_protocol::{
    ActionArgs, ActionKind, ConsentAnswer, ConsentId, Digest, ErrorCode, Key, NavigateArgs, Op,
    OpPrepareBody, Origin, PageUrl, PrepareId, PreparedReport, TabRef, UserStep,
};
use url::Url;

use crate::policy::{is_start_address, ProjectPolicy, UrlTarget};
use crate::session::Session;
use crate::settings::{BrowserLevel, ConsentMode};

const TASK_CONSENT: Duration = Duration::from_secs(15 * 60);
pub(crate) const CONSENT_WAIT: Duration = Duration::from_secs(10 * 60);
const MAX_SETTLED: usize = 64;

/// Time budget of one act tool call.
pub const CALL_TIME: CallTime = CallTime {
    total: Duration::from_secs(110),
    commit_reserve: Duration::from_secs(20),
};

/// How long one act tool call may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallTime {
    /// The whole call.
    pub total: Duration,
    /// The part kept for the commit.
    pub commit_reserve: Duration,
}

/// A prepared action and what it is decided against.
#[derive(Debug, Clone, Copy)]
pub struct ActionCheck<'a> {
    /// The `op.prepare` Desktop sent.
    pub prepare: &'a OpPrepareBody,
    /// Classification report.
    pub report: &'a PreparedReport,
    /// Browser policy.
    pub policy: &'a ProjectPolicy,
    /// Session.
    pub session: &'a Session,
    /// The project has a PII policy.
    pub pii_policy_active: bool,
}

/// What happens to a prepared action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionVerdict {
    /// Commit it, with the consent that allowed it.
    Commit(Option<DecisionSource>, Option<ConsentId>),
    /// Ask the person.
    Ask(ConsentAsk),
    /// A request for it is open.
    Pending(ConsentId),
    /// The person takes this step.
    UserStep(UserStep),
    /// Ask the person about this site first.
    AskSite(Origin),
    /// Refuse it.
    Refuse(ErrorCode),
}

/// A consent the person is asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentAsk {
    digest: Digest,
    task_scope: Option<TaskScope>,
    full_address: bool,
    reads: BTreeSet<Origin>,
}

/// How an open request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    /// The person answered.
    Answered(DecisionSource),
    /// The request ended without an answer.
    Ended(ErrorCode),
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
    task: BTreeMap<TaskScope, TaskGrant>,
    settled: VecDeque<(ConsentId, Settlement)>,
}

#[derive(Debug, Clone)]
struct TabAction {
    prepare_id: PrepareId,
    digest: Digest,
    request: Option<Request>,
    once: Option<(Instant, ConsentId)>,
}

#[derive(Debug, Clone)]
struct Request {
    id: ConsentId,
    ask: ConsentAsk,
    deadline: Instant,
}

#[derive(Debug, Clone)]
struct TaskGrant {
    until: Instant,
    reads: BTreeSet<Origin>,
    consent: ConsentId,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct TaskScope {
    origin: Origin,
    target: Target,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Element,
    Screen,
}

enum Requirement {
    Free(Option<DecisionSource>),
    Consent(Need),
    UserStep(UserStep),
    AskSite(Origin),
    Refuse(ErrorCode),
}

struct Need {
    task_scope: Option<TaskScope>,
    full_address: bool,
    carries_data: bool,
    receivers: Vec<Origin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Category {
    Free,
    Click,
    Change,
    Always,
}

impl CallTime {
    /// When a call started at `started` stops waiting for an answer.
    pub fn answer_deadline(&self, started: Instant) -> Instant {
        started + self.total.saturating_sub(self.commit_reserve)
    }

    /// When a call started at `started` ends.
    pub fn deadline(&self, started: Instant) -> Instant {
        started + self.total
    }
}

impl ConsentAsk {
    /// Whether the task answer is offered.
    pub fn task_allowed(&self) -> bool {
        self.task_scope.is_some()
    }

    /// Whether the request shows the whole address.
    pub fn full_address(&self) -> bool {
        self.full_address
    }
}

impl ProjectConsents {
    /// Records a prepared action.
    pub fn prepare(&mut self, check: &ActionCheck<'_>) -> Result<Vec<PrepareId>, ErrorCode> {
        let digest = bound_digest(check)?;
        let tab = &check.prepare.tab;
        let prepare_id = check.prepare.prepare_id.clone();
        let replaced = match self.tabs.get_mut(tab) {
            Some(held) if held.digest == digest => {
                Some(mem::replace(&mut held.prepare_id, prepare_id.clone()))
            }
            _ => {
                let old = self.tabs.insert(
                    tab.clone(),
                    TabAction {
                        prepare_id: prepare_id.clone(),
                        digest,
                        request: None,
                        once: None,
                    },
                );
                old.map(|old| self.end(old, ErrorCode::Cancelled))
            }
        };
        Ok(replaced
            .into_iter()
            .filter(|old| *old != prepare_id)
            .collect())
    }

    /// Decides a prepared action.
    pub fn decide(&mut self, check: &ActionCheck<'_>, now: Instant) -> ActionVerdict {
        self.task.retain(|_, grant| grant.until > now);
        let digest = match bound_digest(check) {
            Ok(digest) => digest,
            Err(code) => return ActionVerdict::Refuse(code),
        };
        let need = match requirement(check) {
            Requirement::UserStep(step) => return ActionVerdict::UserStep(step),
            Requirement::AskSite(origin) => return ActionVerdict::AskSite(origin),
            Requirement::Free(source) => return ActionVerdict::Commit(source, None),
            Requirement::Refuse(code) => return ActionVerdict::Refuse(code),
            Requirement::Consent(need) => need,
        };
        let tab = &check.prepare.tab;
        if let Some(held) = self.held(tab, &digest) {
            if let Some((_, consent)) = held.once.take().filter(|(until, _)| *until > now) {
                return ActionVerdict::Commit(Some(DecisionSource::Once), Some(consent));
            }
        }
        if let Some(consent) = self.task_covers(&need, check.session) {
            return ActionVerdict::Commit(Some(DecisionSource::Task), Some(consent));
        }
        if let Some(id) = self
            .held(tab, &digest)
            .and_then(|held| held.live_request(now))
        {
            return ActionVerdict::Pending(id.clone());
        }
        ActionVerdict::Ask(ConsentAsk {
            digest,
            task_scope: need.task_scope,
            full_address: need.full_address,
            reads: check.session.reads().clone(),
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
    ) -> Result<DecisionSource, AnswerRefused> {
        let held = self
            .tabs
            .values_mut()
            .find(|held| held.request.as_ref().is_some_and(|r| r.id == *consent_id))
            .ok_or(AnswerRefused::Unknown)?;
        let request = held.request.take().ok_or(AnswerRefused::Unknown)?;
        if request.deadline <= now {
            self.settle(request.id, Settlement::Ended(ErrorCode::ConsentExpired));
            return Err(AnswerRefused::Expired);
        }
        if request.ask.digest != *digest {
            held.request = Some(request);
            return Err(AnswerRefused::OtherAction);
        }
        let source = match (answer, request.ask.task_scope.clone()) {
            (ConsentAnswer::Deny, _) => DecisionSource::Denied,
            (ConsentAnswer::Once, _) => {
                held.once = Some((request.deadline, request.id.clone()));
                DecisionSource::Once
            }
            (ConsentAnswer::Task, Some(scope)) => {
                self.task.insert(
                    scope,
                    TaskGrant {
                        until: now + TASK_CONSENT,
                        reads: request.ask.reads,
                        consent: request.id.clone(),
                    },
                );
                DecisionSource::Task
            }
            (ConsentAnswer::Task, None) => {
                held.request = Some(request);
                return Err(AnswerRefused::NotOffered);
            }
        };
        self.settle(request.id, Settlement::Answered(source));
        Ok(source)
    }

    /// Whether the open request offers the task answer.
    pub fn task_allowed(&self, consent_id: &ConsentId) -> bool {
        self.tabs
            .values()
            .filter_map(|held| held.request.as_ref())
            .any(|r| r.id == *consent_id && r.ask.task_allowed())
    }

    /// Takes how a request ended, once.
    pub fn take_settlement(&mut self, consent_id: &ConsentId) -> Option<Settlement> {
        let at = self.settled.iter().position(|(id, _)| id == consent_id)?;
        self.settled.remove(at).map(|(_, settlement)| settlement)
    }

    /// Applies a stop.
    pub fn stop(&mut self) -> Vec<PrepareId> {
        mem::take(&mut self.tabs)
            .into_values()
            .map(|held| self.end(held, ErrorCode::StoppedByUser))
            .collect()
    }

    /// Drops expired actions.
    pub fn expire(&mut self, now: Instant) -> Vec<PrepareId> {
        let expired: Vec<TabRef> = self
            .tabs
            .iter()
            .filter(|(_, held)| {
                held.request.as_ref().is_some_and(|r| r.deadline <= now)
                    || held.once.as_ref().is_some_and(|(until, _)| *until <= now)
            })
            .map(|(tab, _)| tab.clone())
            .collect();
        let mut dropped = Vec::new();
        for tab in expired {
            if let Some(held) = self.tabs.remove(&tab) {
                dropped.push(self.end(held, ErrorCode::ConsentExpired));
            }
        }
        dropped
    }

    /// Drops the prepared action of a tab.
    pub fn invalidate_tab(&mut self, tab: &TabRef) -> Vec<PrepareId> {
        self.tabs
            .remove(tab)
            .map(|held| self.end(held, ErrorCode::Cancelled))
            .into_iter()
            .collect()
    }

    /// Applies `op` on `tab`.
    pub fn follow_op(&mut self, op: Op, tab: &TabRef) -> Vec<PrepareId> {
        match op {
            Op::Navigate | Op::OpenTab | Op::CloseTab | Op::Scroll => self.invalidate_tab(tab),
            Op::ListTabs | Op::ReadPage | Op::Screenshot => Vec::new(),
        }
    }

    /// Applies a level change.
    pub fn follow_level(&mut self, level: BrowserLevel) -> Vec<PrepareId> {
        if level == BrowserLevel::Act {
            return Vec::new();
        }
        self.task.clear();
        mem::take(&mut self.tabs)
            .into_values()
            .map(|held| self.end(held, ErrorCode::Cancelled))
            .collect()
    }

    fn end(&mut self, held: TabAction, code: ErrorCode) -> PrepareId {
        if let Some(request) = held.request {
            self.settle(request.id, Settlement::Ended(code));
        }
        held.prepare_id
    }

    fn settle(&mut self, consent_id: ConsentId, settlement: Settlement) {
        if self.settled.len() == MAX_SETTLED {
            self.settled.pop_front();
        }
        self.settled.push_back((consent_id, settlement));
    }

    fn held(&mut self, tab: &TabRef, digest: &Digest) -> Option<&mut TabAction> {
        self.tabs.get_mut(tab).filter(|held| held.digest == *digest)
    }

    fn task_covers(&self, need: &Need, session: &Session) -> Option<ConsentId> {
        let grant = need
            .task_scope
            .as_ref()
            .and_then(|scope| self.task.get(scope))?;
        let new_reads = session
            .reads()
            .iter()
            .filter(|read| !grant.reads.contains(*read));
        (!(need.carries_data && reads_elsewhere(new_reads, &need.receivers)))
            .then(|| grant.consent.clone())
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

fn bound_digest(check: &ActionCheck<'_>) -> Result<Digest, ErrorCode> {
    let digest = check
        .prepare
        .action_digest(check.session.id(), &check.report.basis_digest);
    if digest == check.report.action_digest {
        Ok(digest)
    } else {
        Err(ErrorCode::NotPrepared)
    }
}

fn requirement(check: &ActionCheck<'_>) -> Requirement {
    let report = check.report;
    let tab_origin = check.session.tab(&check.prepare.tab).map(|tab| &tab.origin);
    if tab_origin != Some(&report.top_origin) {
        return Requirement::Refuse(ErrorCode::TabNotInSession);
    }
    let screen_blocked = check.prepare.action.works_from_screenshot()
        && !check.policy.works_from_screenshots_on(&report.frame_origin);
    let field_step = report
        .user_step
        .is_some_and(|step| step.is_field_step(report.kind));
    if screen_blocked && !field_step {
        return Requirement::Refuse(ErrorCode::ActionBlockedByPolicy);
    }
    let mut receivers = vec![report.frame_origin.clone()];
    receivers.extend(report.destination_origin.clone());
    receivers.dedup();
    if let Some(off_list) = receivers.iter().find(|origin| !check.policy.allows(origin)) {
        return off_list_requirement(check, off_list);
    }
    if let Some(step) = report.user_step {
        return Requirement::UserStep(step);
    }
    let built = match built_address(check) {
        Ok(built) => built,
        Err(code) => return Requirement::Refuse(code),
    };
    let once = |full_address| {
        Requirement::Consent(Need {
            task_scope: None,
            full_address,
            carries_data: true,
            receivers: Vec::new(),
        })
    };
    let kind = effective_kind(report.kind, &check.prepare.action);
    if kind == ActionKind::Delete {
        return once(false);
    }
    if built.is_some() && check.pii_policy_active {
        return once(true);
    }
    let by_kind = kind_category(kind);
    let category = by_kind.max(action_category(check));
    let carries_data = by_kind == Category::Change || built.is_some();
    if let Some(origin) = built {
        receivers = vec![origin];
    }
    let target = if check.prepare.action.works_from_screenshot() {
        Target::Screen
    } else {
        Target::Element
    };
    let need = Need {
        task_scope: match receivers.as_slice() {
            [only] => Some(TaskScope {
                origin: only.clone(),
                target,
            }),
            _ => None,
        },
        full_address: false,
        carries_data,
        receivers,
    };
    if carries_data && reads_elsewhere(check.session.reads(), &need.receivers) {
        return Requirement::Consent(need);
    }
    let trusted = !check.prepare.action.works_from_screenshot()
        && need
            .receivers
            .iter()
            .all(|origin| check.policy.trusts(origin));
    match category {
        Category::Free => Requirement::Free(None),
        Category::Always => Requirement::Consent(need),
        _ if trusted => Requirement::Free(Some(DecisionSource::Trusted)),
        Category::Click if check.policy.consent() == ConsentMode::Relaxed => {
            Requirement::Free(Some(DecisionSource::Relaxed))
        }
        _ => Requirement::Consent(need),
    }
}

fn off_list_requirement(check: &ActionCheck<'_>, origin: &Origin) -> Requirement {
    if check.session.denies_site(origin) {
        Requirement::Refuse(ErrorCode::ConsentDenied)
    } else if check.report.user_step.is_none() && check.policy.asks_about(origin) {
        Requirement::AskSite(origin.clone())
    } else {
        Requirement::Refuse(ErrorCode::OriginNotAllowed)
    }
}

fn built_address(check: &ActionCheck<'_>) -> Result<Option<Origin>, ErrorCode> {
    let ActionArgs::Navigate(NavigateArgs { url: Some(url), .. }) = &check.prepare.action else {
        return Ok(None);
    };
    if check.policy.url_target(url)? == UrlTarget::NewSite {
        return Err(ErrorCode::OriginNotAllowed);
    }
    if is_start_address(url) {
        return Ok(None);
    }
    url_origin(url).map(Some).ok_or(ErrorCode::UrlNotFromPage)
}

fn url_origin(url: &PageUrl) -> Option<Origin> {
    let parsed = Url::parse(url.as_str()).ok()?;
    Origin::new(parsed.origin().ascii_serialization()).ok()
}

fn effective_kind(reported: ActionKind, action: &ActionArgs) -> ActionKind {
    let floor = match action {
        ActionArgs::Type(_) | ActionArgs::TypeFocus(_) => ActionKind::Input,
        ActionArgs::Upload(_) => ActionKind::Upload,
        ActionArgs::Select(_) | ActionArgs::DialogRespond(_) | ActionArgs::PressChord(_) => {
            ActionKind::Interact
        }
        ActionArgs::PressKey(args) => match args.key {
            Key::Enter => ActionKind::Submit,
            Key::Backspace | Key::Delete => ActionKind::Input,
            _ => ActionKind::Interact,
        },
        ActionArgs::Click(_) | ActionArgs::ClickPoint(_) | ActionArgs::Navigate(_) => {
            ActionKind::Navigate
        }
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

fn kind_category(kind: ActionKind) -> Category {
    match kind {
        ActionKind::Read | ActionKind::Navigate => Category::Free,
        ActionKind::Interact => Category::Click,
        ActionKind::Input | ActionKind::Submit | ActionKind::Upload | ActionKind::Delete => {
            Category::Change
        }
    }
}

fn action_category(check: &ActionCheck<'_>) -> Category {
    let opened_by_agent = check
        .session
        .tab(&check.prepare.tab)
        .is_some_and(|tab| tab.opened_by_agent);
    match check.prepare.action {
        ActionArgs::Navigate(NavigateArgs {
            history: Some(_), ..
        }) => Category::Always,
        ActionArgs::CloseTab(_) if !opened_by_agent => Category::Always,
        ref action if action.works_from_screenshot() => Category::Change,
        _ => Category::Free,
    }
}

fn reads_elsewhere<'a>(reads: impl IntoIterator<Item = &'a Origin>, receivers: &[Origin]) -> bool {
    reads
        .into_iter()
        .any(|read| receivers.iter().any(|receiver| receiver != read))
}

#[cfg(test)]
mod tests {
    use super::*;
    use speedwave_browser_protocol::{
        Chord, ClickArgs, ClickPointArgs, EmptyBody, HistoryStep, LinkRef, MouseButton, PageUrl,
        PressChordArgs, PressKeyArgs, SessionId, SitesMode, TabInfo, TypeArgs, TypeFocusArgs,
        UploadArgs, UploadFile, WaitArgs,
    };

    use crate::settings::{BrowserSettings, SiteRule};

    const JIRA: &str = "https://jira.example.com";
    const WIKI: &str = "https://wiki.example.com";
    const EXCEL: &str = "https://excel.example.com";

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
                allowlist: [JIRA, WIKI, EXCEL]
                    .iter()
                    .map(|site| SiteRule {
                        site: (*site).into(),
                        build_urls: *site == JIRA,
                        trusted: trusted.contains(site),
                        work_from_screenshots: *site == EXCEL,
                    })
                    .collect(),
                consent,
                screenshot: true,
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
        session.add_tab(tab("t4"), origin(EXCEL), "Excel");
        session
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
            replace: false,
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
        ActionArgs::PressKey(PressKeyArgs { key, element: None })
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

    fn close() -> ActionArgs {
        ActionArgs::CloseTab(EmptyBody {})
    }

    fn report(kind: ActionKind, frame: &str, n: u8) -> PreparedReport {
        PreparedReport {
            kind,
            user_step: None,
            top_origin: origin(frame),
            frame_origin: origin(frame),
            destination_origin: None,
            basis_digest: digest(n),
            action_digest: digest(0),
            step_field: None,
        }
    }

    fn sent_to(kind: ActionKind, frame: &str, destination: &str, n: u8) -> PreparedReport {
        PreparedReport {
            destination_origin: Some(origin(destination)),
            ..report(kind, frame, n)
        }
    }

    struct Case {
        policy: ProjectPolicy,
        session: Session,
        pii: bool,
        consents: ProjectConsents,
        now: Instant,
    }

    impl Case {
        fn new(consent: ConsentMode, trusted: &[&str]) -> Self {
            Self {
                policy: policy(consent, trusted),
                session: session(),
                pii: false,
                consents: ProjectConsents::default(),
                now: Instant::now(),
            }
        }

        fn bound(
            &self,
            tab_name: &str,
            action: &ActionArgs,
            report: &PreparedReport,
            id: &str,
        ) -> (OpPrepareBody, PreparedReport) {
            let body = OpPrepareBody {
                prepare_id: prepare_id(id),
                tab: tab(tab_name),
                action: action.clone(),
                ttl_ms: 1000,
            };
            let mut report = report.clone();
            report.action_digest = body.action_digest(self.session.id(), &report.basis_digest);
            (body, report)
        }

        fn run(
            &mut self,
            body: &OpPrepareBody,
            report: &PreparedReport,
        ) -> (Result<Vec<PrepareId>, ErrorCode>, ActionVerdict) {
            let check = ActionCheck {
                prepare: body,
                report,
                policy: &self.policy,
                session: &self.session,
                pii_policy_active: self.pii,
            };
            let replaced = self.consents.prepare(&check);
            let verdict = self.consents.decide(&check, self.now);
            (replaced, verdict)
        }

        fn decide(
            &mut self,
            tab_name: &str,
            action: &ActionArgs,
            report: &PreparedReport,
        ) -> ActionVerdict {
            let (body, report) = self.bound(tab_name, action, report, "p");
            self.run(&body, &report).1
        }

        fn ask_and_answer(
            &mut self,
            tab_name: &str,
            action: &ActionArgs,
            report: &PreparedReport,
            answer: ConsentAnswer,
        ) -> Result<DecisionSource, AnswerRefused> {
            let (body, report) = self.bound(tab_name, action, report, "p");
            let ask = asked(self.run(&body, &report).1);
            assert!(self
                .consents
                .request(&tab(tab_name), consent_id("c1"), ask, self.now));
            self.consents
                .answer(&consent_id("c1"), &report.action_digest, answer, self.now)
        }

        fn read(&mut self, tab_name: &str, page: &str) {
            self.session
                .arrive(Op::ReadPage, &tab(tab_name), origin(page), &self.policy);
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

    fn is_question(verdict: &ActionVerdict) -> bool {
        matches!(verdict, ActionVerdict::Ask(_))
    }

    fn commits(verdict: &ActionVerdict) -> Option<Option<DecisionSource>> {
        match verdict {
            ActionVerdict::Commit(source, _) => Some(*source),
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
            Some(Some(DecisionSource::Relaxed))
        );
        for (action, kind) in [
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (click(), ActionKind::Delete),
            (upload(), ActionKind::Upload),
        ] {
            assert!(
                is_question(&case.decide("t1", &action, &report(kind, JIRA, 2))),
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
                Some(Some(DecisionSource::Trusted)),
                "{kind:?}"
            );
        }
        let delete = asked(case.decide("t1", &click(), &report(ActionKind::Delete, JIRA, 2)));
        assert!(!delete.task_allowed());
        assert!(is_question(&case.decide(
            "t3",
            &typing(),
            &report(ActionKind::Input, WIKI, 3)
        )));
    }

    fn screen_actions() -> [ActionArgs; 3] {
        [
            ActionArgs::ClickPoint(ClickPointArgs {
                coordinate: [812, 433],
                click_count: 1,
                modifiers: vec![],
            }),
            ActionArgs::TypeFocus(TypeFocusArgs {
                text: "Jan\t1200\n".into(),
            }),
            ActionArgs::PressChord(PressChordArgs {
                key: Chord::CtrlB,
                repeat: 1,
            }),
        ]
    }

    #[test]
    fn a_screen_action_asks_in_relaxed_mode_and_offers_the_task_answer() {
        for consent in [ConsentMode::Careful, ConsentMode::Relaxed] {
            let mut case = Case::new(consent, &[JIRA]);
            assert_eq!(
                commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 1))),
                Some(Some(DecisionSource::Trusted))
            );
            for (n, action) in (2..).zip(screen_actions()) {
                let ask =
                    asked(case.decide("t4", &action, &report(ActionKind::Interact, EXCEL, n)));
                assert!(ask.task_allowed(), "{consent:?} {action:?}");
            }
        }
    }

    #[test]
    fn a_screen_action_in_a_document_of_a_site_that_does_not_work_from_screenshots_is_refused() {
        let mut case = Case::new(ConsentMode::Relaxed, &[JIRA]);
        for (n, action) in (1..).zip(screen_actions()) {
            for (tab_name, top, frame) in [("t1", JIRA, JIRA), ("t4", EXCEL, WIKI)] {
                let in_frame = PreparedReport {
                    frame_origin: origin(frame),
                    ..report(ActionKind::Interact, top, n)
                };
                assert_eq!(
                    case.decide(tab_name, &action, &in_frame),
                    ActionVerdict::Refuse(ErrorCode::ActionBlockedByPolicy),
                    "{action:?} {frame}"
                );
            }
        }
        let screen_page_in_frame = PreparedReport {
            frame_origin: origin(EXCEL),
            ..report(ActionKind::Interact, WIKI, 9)
        };
        assert!(is_question(&case.decide(
            "t3",
            &screen_actions()[0],
            &screen_page_in_frame
        )));
    }

    #[test]
    fn a_screen_action_in_a_document_of_a_site_outside_the_list_is_refused_without_a_question() {
        for consent in [ConsentMode::Careful, ConsentMode::Relaxed] {
            let mut case = Case::new(consent, &[]);
            case.policy = ProjectPolicy::new(
                &BrowserSettings {
                    level: BrowserLevel::Act,
                    sites: SitesMode::Ask,
                    allowlist: vec![SiteRule {
                        site: EXCEL.into(),
                        build_urls: false,
                        trusted: false,
                        work_from_screenshots: true,
                    }],
                    consent,
                    screenshot: true,
                    ..BrowserSettings::default()
                },
                false,
            );
            for (n, action) in (1..).zip(screen_actions()) {
                let off_list = PreparedReport {
                    frame_origin: origin("https://elsewhere.example.net"),
                    ..report(ActionKind::Interact, EXCEL, n)
                };
                assert_eq!(
                    case.decide("t4", &action, &off_list),
                    ActionVerdict::Refuse(ErrorCode::ActionBlockedByPolicy),
                    "{consent:?} {action:?}"
                );
            }
        }
    }

    #[test]
    fn a_user_step_under_a_screen_action_stays_the_person_s_step_on_any_site() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let step = PreparedReport {
            user_step: Some(UserStep::Password),
            ..report(ActionKind::Input, JIRA, 1)
        };
        assert_eq!(
            case.decide("t1", &screen_actions()[1], &step),
            ActionVerdict::UserStep(UserStep::Password)
        );
    }

    #[test]
    fn a_step_that_is_not_a_field_under_a_screen_action_outside_a_screen_site_is_refused() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        for (n, (kind, step)) in (1..).zip([
            (ActionKind::Submit, UserStep::Payment),
            (ActionKind::Submit, UserStep::Grant),
            (ActionKind::Interact, UserStep::Captcha),
            (ActionKind::Input, UserStep::Captcha),
        ]) {
            let report = PreparedReport {
                user_step: Some(step),
                ..report(kind, JIRA, n)
            };
            assert_eq!(
                case.decide("t1", &screen_actions()[0], &report),
                ActionVerdict::Refuse(ErrorCode::ActionBlockedByPolicy),
                "{kind:?} {step:?}"
            );
        }
        for (n, step) in (10..).zip([UserStep::OneTimeCode, UserStep::Payment]) {
            let report = PreparedReport {
                user_step: Some(step),
                ..report(ActionKind::Input, JIRA, n)
            };
            assert_eq!(
                case.decide("t1", &screen_actions()[1], &report),
                ActionVerdict::UserStep(step)
            );
        }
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
                is_question(&case.decide("t1", &action, &report(claimed, JIRA, 1))),
                "{action:?}"
            );
        }
        let mut careful = Case::new(ConsentMode::Careful, &[]);
        assert!(is_question(&careful.decide(
            "t1",
            &press(Key::ArrowDown),
            &report(ActionKind::Read, JIRA, 2)
        )));
    }

    #[test]
    fn going_back_and_closing_the_person_s_tab_always_ask_until_a_task_consent() {
        for (consent, trusted) in [
            (ConsentMode::Careful, &[][..]),
            (ConsentMode::Relaxed, &[][..]),
            (ConsentMode::Relaxed, &[JIRA][..]),
        ] {
            let mut case = Case::new(consent, trusted);
            let going_back =
                asked(case.decide("t1", &back(), &report(ActionKind::Navigate, JIRA, 1)));
            assert!(going_back.task_allowed());
            assert!(is_question(&case.decide(
                "t1",
                &close(),
                &report(ActionKind::Read, JIRA, 2)
            )));
            assert_eq!(
                commits(&case.decide("t2", &close(), &report(ActionKind::Read, JIRA, 3))),
                Some(None),
                "the agent's own tab"
            );
        }
        let mut case = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            case.ask_and_answer(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        for (action, n) in [(back(), 2), (close(), 3)] {
            assert_eq!(
                commits(&case.decide("t1", &action, &report(ActionKind::Navigate, JIRA, n))),
                Some(Some(DecisionSource::Task)),
                "{action:?}"
            );
        }
    }

    #[test]
    fn a_report_that_is_not_of_the_prepared_action_is_refused() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let (body, valid) = case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p");
        let forged = PreparedReport {
            action_digest: digest(9),
            ..valid.clone()
        };
        let (replaced, verdict) = case.run(&body, &forged);
        assert_eq!(replaced, Err(ErrorCode::NotPrepared));
        assert_eq!(verdict, ActionVerdict::Refuse(ErrorCode::NotPrepared));
        let other_tab = OpPrepareBody {
            tab: tab("t2"),
            ..body.clone()
        };
        assert_eq!(
            case.run(&other_tab, &valid),
            (
                Err(ErrorCode::NotPrepared),
                ActionVerdict::Refuse(ErrorCode::NotPrepared)
            ),
            "the digest binds the tab"
        );
        assert!(case.run(&body, &valid).0.is_ok());
    }

    #[test]
    fn an_action_off_the_allowlist_or_off_the_tab_s_page_is_refused() {
        let mut case = Case::new(ConsentMode::Relaxed, &[JIRA]);
        for (tab_name, report, code) in [
            (
                "t1",
                PreparedReport {
                    frame_origin: origin("https://evil.test"),
                    ..report(ActionKind::Interact, JIRA, 1)
                },
                ErrorCode::OriginNotAllowed,
            ),
            (
                "t1",
                sent_to(ActionKind::Submit, JIRA, "https://evil.test", 2),
                ErrorCode::OriginNotAllowed,
            ),
            (
                "t1",
                report(ActionKind::Interact, WIKI, 3),
                ErrorCode::TabNotInSession,
            ),
            (
                "t9",
                report(ActionKind::Interact, JIRA, 4),
                ErrorCode::TabNotInSession,
            ),
        ] {
            assert_eq!(
                case.decide(tab_name, &click(), &report),
                ActionVerdict::Refuse(code),
                "{report:?}"
            );
        }
        let user_step_elsewhere = PreparedReport {
            user_step: Some(UserStep::Password),
            frame_origin: origin("https://evil.test"),
            ..report(ActionKind::Input, JIRA, 5)
        };
        assert_eq!(
            case.decide("t1", &typing(), &user_step_elsewhere),
            ActionVerdict::Refuse(ErrorCode::OriginNotAllowed)
        );
    }

    #[test]
    fn in_ask_mode_an_action_on_a_site_off_the_list_asks_about_the_site_first() {
        const HOME: &str = "http://homeassistant.local:8123";
        let mut case = Case::new(ConsentMode::Relaxed, &[]);
        let mut settings = BrowserSettings {
            level: BrowserLevel::Act,
            sites: SitesMode::Ask,
            allowlist: [JIRA, WIKI, EXCEL]
                .iter()
                .map(|site| SiteRule {
                    site: (*site).into(),
                    build_urls: false,
                    trusted: false,
                    work_from_screenshots: false,
                })
                .collect(),
            consent: ConsentMode::Relaxed,
            ..BrowserSettings::default()
        };
        case.policy = ProjectPolicy::new(&settings, false);
        case.session.add_tab(tab("t5"), origin(HOME), "Overview");
        let in_frame = PreparedReport {
            frame_origin: origin("https://widget.test"),
            ..report(ActionKind::Interact, JIRA, 2)
        };
        for (tab_name, report, asked) in [
            ("t5", report(ActionKind::Navigate, HOME, 1), HOME),
            ("t1", in_frame, "https://widget.test"),
            (
                "t1",
                sent_to(ActionKind::Submit, JIRA, "https://form.test", 3),
                "https://form.test",
            ),
        ] {
            assert_eq!(
                case.decide(tab_name, &click(), &report),
                ActionVerdict::AskSite(origin(asked)),
                "{report:?}"
            );
        }
        case.session
            .add_tab(tab("t6"), origin("http://10.0.0.1"), "Router");
        let step = PreparedReport {
            user_step: Some(UserStep::Password),
            ..report(ActionKind::Input, HOME, 4)
        };
        for (tab_name, action, report) in [
            (
                "t6",
                click(),
                report(ActionKind::Navigate, "http://10.0.0.1", 5),
            ),
            ("t5", typing(), step),
        ] {
            assert_eq!(
                case.decide(tab_name, &action, &report),
                ActionVerdict::Refuse(ErrorCode::OriginNotAllowed),
                "{report:?}"
            );
        }
        case.session.deny_site(origin("https://form.test"));
        assert_eq!(
            case.decide(
                "t1",
                &click(),
                &sent_to(ActionKind::Submit, JIRA, "https://form.test", 6)
            ),
            ActionVerdict::Refuse(ErrorCode::ConsentDenied)
        );
        settings.allowlist.push(SiteRule {
            site: HOME.into(),
            build_urls: false,
            trusted: false,
            work_from_screenshots: false,
        });
        case.policy = ProjectPolicy::new(&settings, false);
        assert_eq!(
            case.decide("t5", &click(), &report(ActionKind::Interact, HOME, 7)),
            ActionVerdict::Commit(Some(DecisionSource::Relaxed), None),
            "after Allow the action follows the action rules"
        );
        assert!(matches!(
            case.decide("t5", &typing(), &report(ActionKind::Input, HOME, 9)),
            ActionVerdict::Ask(_)
        ));
        let mut list = settings.clone();
        list.sites = SitesMode::List;
        list.allowlist.pop();
        case.policy = ProjectPolicy::new(&list, false);
        assert_eq!(
            case.decide("t5", &click(), &report(ActionKind::Navigate, HOME, 8)),
            ActionVerdict::Refuse(ErrorCode::OriginNotAllowed)
        );
    }

    #[test]
    fn a_built_address_is_decided_only_after_the_address_rule() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let nav = report(ActionKind::Navigate, WIKI, 1);
        for (url, code) in [
            ("https://wiki.example.com/x?q=1", ErrorCode::UrlNotFromPage),
            ("https://evil.test/?q=1", ErrorCode::OriginNotAllowed),
            ("https://accounts.google.com/", ErrorCode::OriginDeniedFixed),
        ] {
            assert_eq!(
                case.decide("t3", &navigate_url(url), &nav),
                ActionVerdict::Refuse(code),
                "{url}"
            );
        }
    }

    #[test]
    fn a_once_consent_runs_its_action_one_time() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer("t1", &click(), &action, ConsentAnswer::Once),
            Ok(DecisionSource::Once)
        );
        assert_eq!(
            commits(&case.decide("t1", &click(), &action)),
            Some(Some(DecisionSource::Once))
        );
        assert!(is_question(&case.decide("t1", &click(), &action)));
    }

    #[test]
    fn a_once_consent_does_not_run_another_action() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let first = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer("t1", &click(), &first, ConsentAnswer::Once),
            Ok(DecisionSource::Once)
        );
        assert!(is_question(&case.decide(
            "t1",
            &click(),
            &report(ActionKind::Interact, JIRA, 2)
        )));
        assert!(
            is_question(&case.decide("t1", &click(), &first)),
            "another action on the tab dropped the consent"
        );
        assert!(is_question(&case.decide(
            "t3",
            &click(),
            &report(ActionKind::Interact, WIKI, 1)
        )));
    }

    #[test]
    fn an_answer_must_name_the_asked_action_an_open_request_and_an_offered_answer() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let (body, action) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p");
        let ask = asked(case.run(&body, &action).1);
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        let asked_for = action.action_digest;
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &digest(9), ConsentAnswer::Once, case.now),
            Err(AnswerRefused::OtherAction)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c9"), &asked_for, ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Unknown)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &asked_for, ConsentAnswer::Once, case.now),
            Ok(DecisionSource::Once)
        );
        assert_eq!(
            case.consents
                .answer(&consent_id("c1"), &asked_for, ConsentAnswer::Once, case.now),
            Err(AnswerRefused::Unknown),
            "an answered request takes no second answer"
        );

        let (body, delete) = case.bound("t1", &click(), &report(ActionKind::Delete, JIRA, 2), "p");
        let ask = asked(case.run(&body, &delete).1);
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c2"), ask, case.now));
        assert_eq!(
            case.consents.answer(
                &consent_id("c2"),
                &delete.action_digest,
                ConsentAnswer::Task,
                case.now
            ),
            Err(AnswerRefused::NotOffered)
        );
    }

    #[test]
    fn a_request_and_a_once_consent_expire_after_ten_minutes() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let (body, action) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p");
        let ask = asked(case.run(&body, &action).1);
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        case.later(10);
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &action.action_digest,
                ConsentAnswer::Once,
                case.now
            ),
            Err(AnswerRefused::Expired)
        );

        let mut late = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            late.ask_and_answer("t1", &click(), &action, ConsentAnswer::Once),
            Ok(DecisionSource::Once)
        );
        late.later(10);
        assert!(is_question(&late.decide("t1", &click(), &action)));
    }

    struct Ac1Case {
        name: &'static str,
        tab: &'static str,
        action: ActionArgs,
        kind: ActionKind,
        frame: &'static str,
        read_first: Option<(&'static str, &'static str)>,
    }

    fn every_category() -> Vec<Ac1Case> {
        let on_jira = |name, action, kind| Ac1Case {
            name,
            tab: "t1",
            action,
            kind,
            frame: JIRA,
            read_first: None,
        };
        vec![
            on_jira("click", click(), ActionKind::Interact),
            on_jira("type", typing(), ActionKind::Input),
            on_jira("submit", click(), ActionKind::Submit),
            on_jira("delete", click(), ActionKind::Delete),
            on_jira("upload", upload(), ActionKind::Upload),
            Ac1Case {
                name: "built address after a read",
                tab: "t3",
                action: navigate_url("https://jira.example.com/issues/?jql=text~secret"),
                kind: ActionKind::Navigate,
                frame: WIKI,
                read_first: Some(("t3", WIKI)),
            },
        ]
    }

    impl Ac1Case {
        fn start(&self) -> Case {
            let mut case = Case::new(ConsentMode::Careful, &[]);
            if let Some((tab_name, page)) = self.read_first {
                case.read(tab_name, page);
            }
            case
        }

        fn report(&self, n: u8) -> PreparedReport {
            report(self.kind, self.frame, n)
        }
    }

    #[test]
    fn a_once_consent_of_every_category_does_not_run_an_action_with_another_digest() {
        for c in every_category() {
            let mut case = c.start();
            assert_eq!(
                case.ask_and_answer(c.tab, &c.action, &c.report(1), ConsentAnswer::Once),
                Ok(DecisionSource::Once),
                "{}",
                c.name
            );
            assert!(
                is_question(&case.decide(c.tab, &c.action, &c.report(2))),
                "{}",
                c.name
            );
        }
    }

    #[test]
    fn a_request_and_a_once_consent_of_every_category_expire() {
        for c in every_category() {
            let mut case = c.start();
            let (body, bound) = case.bound(c.tab, &c.action, &c.report(1), "p");
            let ask = asked(case.run(&body, &bound).1);
            assert!(case
                .consents
                .request(&tab(c.tab), consent_id("c1"), ask, case.now));
            case.later(10);
            assert_eq!(
                case.consents.answer(
                    &consent_id("c1"),
                    &bound.action_digest,
                    ConsentAnswer::Once,
                    case.now
                ),
                Err(AnswerRefused::Expired),
                "{}",
                c.name
            );

            let mut late = c.start();
            assert_eq!(
                late.ask_and_answer(c.tab, &c.action, &c.report(1), ConsentAnswer::Once),
                Ok(DecisionSource::Once),
                "{}",
                c.name
            );
            late.later(10);
            assert!(
                is_question(&late.decide(c.tab, &c.action, &c.report(1))),
                "{}",
                c.name
            );
        }
    }

    #[test]
    fn a_late_answer_settles_as_expired_and_grants_nothing() {
        for answer in [ConsentAnswer::Once, ConsentAnswer::Task] {
            let mut case = Case::new(ConsentMode::Careful, &[]);
            let bound = open_request(&mut case, 1, "c1");
            case.later(10);
            assert_eq!(
                case.consents
                    .answer(&consent_id("c1"), &bound.action_digest, answer, case.now),
                Err(AnswerRefused::Expired)
            );
            assert_eq!(
                case.consents.take_settlement(&consent_id("c1")),
                Some(Settlement::Ended(ErrorCode::ConsentExpired))
            );
            assert!(is_question(&case.decide(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1)
            )));
            assert!(is_question(&case.decide(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 2)
            )));
        }
    }

    #[test]
    fn tab_titles_from_list_tabs_count_as_a_read_for_the_flow_rule() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        assert_eq!(
            commits(&case.decide("t1", &typing(), &report(ActionKind::Input, JIRA, 1))),
            Some(Some(DecisionSource::Trusted))
        );
        case.session.read_titles(&[TabInfo {
            tab: tab("t3"),
            title: "Wiki".into(),
            origin: origin(WIKI),
        }]);
        assert!(is_question(&case.decide(
            "t1",
            &typing(),
            &report(ActionKind::Input, JIRA, 2)
        )));
    }

    #[test]
    fn a_repeated_call_meets_the_open_request() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        let (first, bound) = case.bound("t1", &click(), &action, "p1");
        let ask = asked(case.run(&first, &bound).1);
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        let (again, bound) = case.bound("t1", &click(), &action, "p2");
        assert_eq!(
            case.run(&again, &bound),
            (
                Ok(vec![prepare_id("p1")]),
                ActionVerdict::Pending(consent_id("c1"))
            )
        );
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Once,
                case.now
            ),
            Ok(DecisionSource::Once)
        );
        assert_eq!(
            commits(&case.run(&again, &bound).1),
            Some(Some(DecisionSource::Once))
        );
    }

    fn open_request(case: &mut Case, n: u8, id: &str) -> PreparedReport {
        let (body, bound) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, n), "p1");
        let ask = asked(case.run(&body, &bound).1);
        assert!(ask.task_allowed());
        assert!(case
            .consents
            .request(&tab("t1"), consent_id(id), ask, case.now));
        bound
    }

    #[test]
    fn an_answer_settles_its_request_once_and_once_runs_one_commit() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut case, 1, "c1");
        assert!(case.consents.task_allowed(&consent_id("c1")));
        assert_eq!(case.consents.take_settlement(&consent_id("c1")), None);
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Once,
                case.now
            ),
            Ok(DecisionSource::Once)
        );
        assert!(!case.consents.task_allowed(&consent_id("c1")));
        assert_eq!(
            case.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Answered(DecisionSource::Once))
        );
        assert_eq!(case.consents.take_settlement(&consent_id("c1")), None);
        let (again, bound) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p2");
        let commits_of = |verdicts: &[ActionVerdict]| {
            verdicts
                .iter()
                .filter(|v| {
                    **v == ActionVerdict::Commit(Some(DecisionSource::Once), Some(consent_id("c1")))
                })
                .count()
        };
        let verdicts: Vec<ActionVerdict> = (0..3).map(|_| case.run(&again, &bound).1).collect();
        assert_eq!(commits_of(&verdicts), 1);
        assert!(is_question(&verdicts[2]));
    }

    #[test]
    fn a_denial_settles_as_denied() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut case, 1, "c1");
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Deny,
                case.now
            ),
            Ok(DecisionSource::Denied)
        );
        assert_eq!(
            case.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Answered(DecisionSource::Denied))
        );
    }

    #[test]
    fn a_request_that_ends_unanswered_settles_with_the_reason_and_names_its_prepare() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        open_request(&mut case, 1, "c1");
        let (second, other) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 2), "p2");
        assert_eq!(case.run(&second, &other).0, Ok(vec![prepare_id("p1")]));
        assert_eq!(
            case.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Ended(ErrorCode::Cancelled))
        );

        let mut stopped = Case::new(ConsentMode::Careful, &[]);
        open_request(&mut stopped, 1, "c1");
        assert_eq!(stopped.consents.stop(), [prepare_id("p1")]);
        assert_eq!(
            stopped.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Ended(ErrorCode::StoppedByUser))
        );
        assert!(stopped.consents.stop().is_empty());

        let mut lowered = Case::new(ConsentMode::Careful, &[]);
        open_request(&mut lowered, 1, "c1");
        assert_eq!(
            lowered.consents.follow_level(BrowserLevel::Browse),
            [prepare_id("p1")]
        );
        assert_eq!(
            lowered.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Ended(ErrorCode::Cancelled))
        );

        let mut late = Case::new(ConsentMode::Careful, &[]);
        open_request(&mut late, 1, "c1");
        late.later(9);
        assert!(late.consents.expire(late.now).is_empty());
        late.later(1);
        assert_eq!(late.consents.expire(late.now), [prepare_id("p1")]);
        assert_eq!(
            late.consents.take_settlement(&consent_id("c1")),
            Some(Settlement::Ended(ErrorCode::ConsentExpired))
        );
    }

    #[test]
    fn every_text_that_names_the_task_consent_gives_its_length() {
        let minutes = TASK_CONSENT.as_secs() / 60;
        for (name, text) in [
            (
                "panel button",
                include_str!("../../../browser-extension/src/panel/components.ts"),
            ),
            (
                "panel answer",
                include_str!("../../../browser-extension/src/panel/view.ts"),
            ),
            (
                "Desktop settings",
                include_str!(
                    "../../../desktop/src/src/app/integrations/browser-integration/browser-settings.component.ts"
                ),
            ),
            (
                "browser skill",
                include_str!(
                    "../../../containers/claude-resources/skills/integrations/browser/SKILL.md"
                ),
            ),
        ] {
            let words: Vec<&str> = text
                .lines()
                .filter(|line| line.to_lowercase().contains("allow"))
                .flat_map(str::split_whitespace)
                .collect();
            let named: Vec<&str> = words
                .windows(2)
                .filter(|pair| pair[1].starts_with("minute"))
                .map(|pair| pair[0])
                .collect();
            assert!(!named.is_empty(), "the {name} text names no length");
            for count in named {
                assert_eq!(
                    count.parse::<u64>().ok(),
                    Some(minutes),
                    "the {name} text says {count} minutes"
                );
            }
        }
    }

    #[test]
    fn a_stop_keeps_the_task_consents_and_an_unused_once_consent_expires() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut case, 1, "c1");
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Task,
                case.now
            ),
            Ok(DecisionSource::Task)
        );
        case.consents.stop();
        assert_eq!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 3))),
            Some(Some(DecisionSource::Task))
        );

        let mut once = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut once, 1, "c1");
        assert_eq!(
            once.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Once,
                once.now
            ),
            Ok(DecisionSource::Once)
        );
        once.later(10);
        assert_eq!(once.consents.expire(once.now), [prepare_id("p1")]);
    }

    #[test]
    fn a_commit_names_the_consent_that_allowed_it_also_on_a_retry() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut case, 1, "c1");
        case.consents
            .answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Once,
                case.now,
            )
            .unwrap_or_else(|e| panic!("{e:?}"));
        let (retry, bound) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p2");
        assert_eq!(
            case.run(&retry, &bound).1,
            ActionVerdict::Commit(Some(DecisionSource::Once), Some(consent_id("c1")))
        );

        let mut task = Case::new(ConsentMode::Careful, &[]);
        let bound = open_request(&mut task, 1, "c7");
        task.consents
            .answer(
                &consent_id("c7"),
                &bound.action_digest,
                ConsentAnswer::Task,
                task.now,
            )
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(
            task.decide("t1", &typing(), &report(ActionKind::Input, JIRA, 4)),
            ActionVerdict::Commit(Some(DecisionSource::Task), Some(consent_id("c7")))
        );
        assert_eq!(
            Case::new(ConsentMode::Relaxed, &[]).decide(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1)
            ),
            ActionVerdict::Commit(Some(DecisionSource::Relaxed), None)
        );
    }

    #[test]
    fn a_move_or_close_of_the_tab_drops_its_action_and_a_read_does_not() {
        for (op, drops) in [
            (Op::Navigate, true),
            (Op::OpenTab, true),
            (Op::CloseTab, true),
            (Op::Scroll, true),
            (Op::ReadPage, false),
            (Op::Screenshot, false),
            (Op::ListTabs, false),
        ] {
            let mut case = Case::new(ConsentMode::Careful, &[]);
            open_request(&mut case, 1, "c1");
            let dropped = case.consents.follow_op(op, &tab("t1"));
            assert_eq!(dropped == [prepare_id("p1")], drops, "{op:?}");
            assert_eq!(
                case.consents.take_settlement(&consent_id("c1")),
                drops.then_some(Settlement::Ended(ErrorCode::Cancelled)),
                "{op:?}"
            );
        }
    }

    #[test]
    fn a_call_waits_for_the_answer_until_its_commit_reserve() {
        let started = Instant::now();
        assert_eq!(
            CALL_TIME.answer_deadline(started) - started,
            Duration::from_secs(90)
        );
        assert_eq!(
            CALL_TIME.deadline(started) - started,
            Duration::from_secs(110)
        );
        let odd = CallTime {
            total: Duration::from_secs(5),
            commit_reserve: Duration::from_secs(9),
        };
        assert_eq!(odd.answer_deadline(started), started);
        assert!(
            CALL_TIME.total < Duration::from_secs(120),
            "under the hub's worker timeout"
        );
    }

    #[test]
    fn the_settled_requests_stay_bounded() {
        let mut consents = ProjectConsents::default();
        for n in 0..=MAX_SETTLED {
            consents.settle(
                consent_id(&format!("c{n}")),
                Settlement::Ended(ErrorCode::Cancelled),
            );
        }
        assert_eq!(consents.take_settlement(&consent_id("c0")), None);
        assert!(consents
            .take_settlement(&consent_id(&format!("c{MAX_SETTLED}")))
            .is_some());
    }

    #[test]
    fn another_action_on_the_tab_drops_the_prepared_one_and_its_request() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let (first, bound) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 1), "p1");
        let ask = asked(case.run(&first, &bound).1);
        assert!(case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
        let (second, other) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 2), "p2");
        assert_eq!(case.run(&second, &other).0, Ok(vec![prepare_id("p1")]));
        assert_eq!(
            case.consents.answer(
                &consent_id("c1"),
                &bound.action_digest,
                ConsentAnswer::Once,
                case.now
            ),
            Err(AnswerRefused::Unknown)
        );
        assert_eq!(case.consents.invalidate_tab(&tab("t1")), [prepare_id("p2")]);
        assert!(case.consents.invalidate_tab(&tab("t1")).is_empty());
    }

    #[test]
    fn a_request_opens_only_for_the_action_prepared_on_the_tab() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let ask = asked(case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 1)));
        let (other, bound) =
            case.bound("t1", &click(), &report(ActionKind::Interact, JIRA, 2), "p2");
        assert!(case.run(&other, &bound).0.is_ok());
        assert!(!case
            .consents
            .request(&tab("t1"), consent_id("c1"), ask, case.now));
    }

    #[test]
    fn a_task_consent_covers_every_kind_but_delete_on_one_origin_for_fifteen_minutes() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            case.ask_and_answer(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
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
                Some(Some(DecisionSource::Task)),
                "{kind:?}"
            );
        }
        assert!(is_question(&case.decide(
            "t1",
            &click(),
            &report(ActionKind::Delete, JIRA, 7)
        )));
        assert!(is_question(&case.decide(
            "t3",
            &click(),
            &report(ActionKind::Interact, WIKI, 8)
        )));
        case.later(14);
        assert!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 9))).is_some()
        );
        case.later(1);
        assert!(is_question(&case.decide(
            "t1",
            &click(),
            &report(ActionKind::Interact, JIRA, 10)
        )));
    }

    #[test]
    fn a_denied_request_is_closed_and_the_next_call_asks_again() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let action = report(ActionKind::Interact, JIRA, 1);
        assert_eq!(
            case.ask_and_answer("t1", &click(), &action, ConsentAnswer::Deny),
            Ok(DecisionSource::Denied)
        );
        assert!(is_question(&case.decide("t1", &click(), &action)));
    }

    #[test]
    fn a_submit_to_another_origin_is_asked_once_and_needs_both_origins_trusted() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        let cross = sent_to(ActionKind::Submit, JIRA, WIKI, 1);
        let ask = asked(case.decide("t1", &click(), &cross));
        assert!(!ask.task_allowed());
        let mut both = Case::new(ConsentMode::Careful, &[JIRA, WIKI]);
        assert_eq!(
            commits(&both.decide("t1", &click(), &cross)),
            Some(Some(DecisionSource::Trusted))
        );
    }

    #[test]
    fn data_written_to_another_origin_after_a_read_needs_consent_even_on_a_trusted_site() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA]);
        case.read("t1", JIRA);
        assert_eq!(
            commits(&case.decide("t1", &typing(), &report(ActionKind::Input, JIRA, 1))),
            Some(Some(DecisionSource::Trusted))
        );
        case.read("t3", WIKI);
        for (action, kind) in [
            (typing(), ActionKind::Input),
            (click(), ActionKind::Submit),
            (upload(), ActionKind::Upload),
        ] {
            let ask = asked(case.decide("t1", &action, &report(kind, JIRA, 2)));
            assert!(ask.task_allowed(), "{kind:?}");
        }
        assert_eq!(
            commits(&case.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 3))),
            Some(Some(DecisionSource::Trusted)),
            "a click carries no data"
        );
    }

    #[test]
    fn a_submit_after_reading_its_own_page_is_a_flow_to_its_destination() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA, WIKI]);
        case.read("t1", JIRA);
        assert!(is_question(&case.decide(
            "t1",
            &click(),
            &sent_to(ActionKind::Submit, JIRA, WIKI, 1)
        )));
    }

    #[test]
    fn a_frame_that_posts_to_the_read_origin_is_a_flow_to_the_frame() {
        let mut case = Case::new(ConsentMode::Careful, &[JIRA, WIKI]);
        case.read("t1", JIRA);
        let framed = PreparedReport {
            frame_origin: origin(WIKI),
            ..sent_to(ActionKind::Input, JIRA, JIRA, 1)
        };
        assert!(is_question(&case.decide("t1", &typing(), &framed)));
    }

    #[test]
    fn a_task_consent_covers_the_flow_only_for_the_reads_it_was_given_over() {
        let mut excel = Case::new(ConsentMode::Careful, &[]);
        excel.read("t1", JIRA);
        assert_eq!(
            excel.ask_and_answer(
                "t4",
                &typing(),
                &report(ActionKind::Input, EXCEL, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        for n in 2..6 {
            assert_eq!(
                commits(&excel.decide("t4", &typing(), &report(ActionKind::Input, EXCEL, n))),
                Some(Some(DecisionSource::Task)),
                "cell {n}"
            );
        }
        excel.read("t3", WIKI);
        assert!(is_question(&excel.decide(
            "t4",
            &typing(),
            &report(ActionKind::Input, EXCEL, 7)
        )));

        let mut jira = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            jira.ask_and_answer(
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        jira.read("t3", WIKI);
        assert!(is_question(&jira.decide(
            "t1",
            &typing(),
            &report(ActionKind::Input, JIRA, 2)
        )));
        assert_eq!(
            commits(&jira.decide("t1", &click(), &report(ActionKind::Interact, JIRA, 3))),
            Some(Some(DecisionSource::Task)),
            "a click carries no data"
        );
    }

    #[test]
    fn a_task_consent_for_an_element_action_does_not_cover_a_screen_action() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        assert_eq!(
            case.ask_and_answer(
                "t4",
                &typing(),
                &report(ActionKind::Input, EXCEL, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        for (n, action) in (2..).zip(screen_actions()) {
            let ask = asked(case.decide("t4", &action, &report(ActionKind::Interact, EXCEL, n)));
            assert!(ask.task_allowed(), "{action:?}");
        }
        assert_eq!(
            commits(&case.decide("t4", &typing(), &report(ActionKind::Input, EXCEL, 9))),
            Some(Some(DecisionSource::Task))
        );
    }

    #[test]
    fn a_task_consent_for_a_screen_action_covers_later_screen_actions_on_its_site_only() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let [point, ..] = screen_actions();
        assert_eq!(
            case.ask_and_answer(
                "t4",
                &point,
                &report(ActionKind::Interact, EXCEL, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        for (n, action) in (2..).zip(screen_actions()) {
            assert_eq!(
                commits(&case.decide("t4", &action, &report(ActionKind::Interact, EXCEL, n))),
                Some(Some(DecisionSource::Task)),
                "{action:?}"
            );
        }
        assert!(is_question(&case.decide(
            "t4",
            &typing(),
            &report(ActionKind::Input, EXCEL, 6)
        )));
        case.later(14);
        assert!(
            commits(&case.decide("t4", &point, &report(ActionKind::Interact, EXCEL, 7))).is_some()
        );
        case.later(1);
        assert!(is_question(&case.decide(
            "t4",
            &point,
            &report(ActionKind::Interact, EXCEL, 8)
        )));
    }

    #[test]
    fn a_task_consent_for_a_screen_action_ends_for_typing_after_a_read_elsewhere() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let [point, type_focus, _] = screen_actions();
        assert_eq!(
            case.ask_and_answer(
                "t4",
                &point,
                &report(ActionKind::Interact, EXCEL, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        case.read("t3", WIKI);
        assert!(is_question(&case.decide(
            "t4",
            &type_focus,
            &report(ActionKind::Input, EXCEL, 2)
        )));
        assert_eq!(
            commits(&case.decide("t4", &point, &report(ActionKind::Interact, EXCEL, 3))),
            Some(Some(DecisionSource::Task)),
            "a point click carries no data"
        );
    }

    #[test]
    fn a_once_consent_runs_a_point_click_one_time() {
        let mut case = Case::new(ConsentMode::Relaxed, &[]);
        let [point, ..] = screen_actions();
        let action = report(ActionKind::Interact, EXCEL, 1);
        assert_eq!(
            case.ask_and_answer("t4", &point, &action, ConsentAnswer::Once),
            Ok(DecisionSource::Once)
        );
        assert_eq!(
            commits(&case.decide("t4", &point, &action)),
            Some(Some(DecisionSource::Once))
        );
        assert!(is_question(&case.decide("t4", &point, &action)));
    }

    #[test]
    fn an_address_the_agent_builds_after_reading_another_origin_needs_consent() {
        let mut case = Case::new(ConsentMode::Careful, &[]);
        let search = navigate_url("https://jira.example.com/issues/?jql=text~secret");
        let nav = report(ActionKind::Navigate, WIKI, 1);
        assert_eq!(commits(&case.decide("t3", &search, &nav)), Some(None));
        case.read("t1", JIRA);
        assert_eq!(
            commits(&case.decide("t3", &search, &nav)),
            Some(None),
            "only the target's own content was read"
        );
        case.read("t3", WIKI);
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
                "t1",
                &click(),
                &report(ActionKind::Interact, JIRA, 1),
                ConsentAnswer::Task
            ),
            Ok(DecisionSource::Task)
        );
        let (other, bound) =
            case.bound("t3", &click(), &report(ActionKind::Interact, WIKI, 3), "p3");
        assert!(case.run(&other, &bound).0.is_ok());
        assert!(case.consents.follow_level(BrowserLevel::Act).is_empty());
        let mut cancelled = case.consents.follow_level(BrowserLevel::Browse);
        cancelled.sort();
        assert_eq!(cancelled, [prepare_id("p"), prepare_id("p3")]);
        assert!(is_question(&case.decide(
            "t1",
            &click(),
            &report(ActionKind::Interact, JIRA, 2)
        )));
    }

    #[test]
    fn decision_sources_have_their_journal_names() {
        let names: Vec<String> = [
            DecisionSource::Once,
            DecisionSource::Task,
            DecisionSource::Trusted,
            DecisionSource::Relaxed,
            DecisionSource::UserStep,
            DecisionSource::Denied,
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
}
