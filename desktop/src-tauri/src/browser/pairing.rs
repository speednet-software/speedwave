use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use speedwave_browser_protocol::{
    BrowserInfo, Digest, InstallId, PairingId, PublicKey, PAIRING_WINDOW_SECS,
};
use tokio::sync::oneshot;

use crate::bridges::host_bridge::constant_time_eq;

const PAIRINGS_FILE: &str = "pairings.json";
const PAIRINGS_LOCK_FILE: &str = "pairings.json.lock";
pub(super) const WINDOW: Duration = Duration::from_secs(PAIRING_WINDOW_SECS);
const MAX_FAILED_WINDOWS: usize = 5;
const FAILURE_PERIOD: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PairingRecord {
    pub(super) pairing_id: PairingId,
    pub(super) ext_install_id: InstallId,
    pub(super) origin: String,
    pub(super) label: String,
    pub(super) browser: BrowserInfo,
    pub(super) ext_pub: PublicKey,
    #[serde(with = "hex_digest")]
    pub(super) t_pair: Digest,
    pub(super) created: String,
    pub(super) last_seen: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PairingsFile {
    pairings: Vec<PairingRecord>,
}

pub(super) struct PairingStore {
    path: PathBuf,
    lock: PathBuf,
}

impl PairingStore {
    pub(super) fn new(browser_dir: PathBuf) -> Self {
        Self {
            path: browser_dir.join(PAIRINGS_FILE),
            lock: browser_dir.join(PAIRINGS_LOCK_FILE),
        }
    }

    pub(super) fn list(&self) -> Vec<PairingRecord> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => match serde_json::from_str::<PairingsFile>(&text) {
                Ok(file) => file.pairings,
                Err(_) => {
                    log::warn!("browser pairings file does not parse; treating it as empty");
                    Vec::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                log::warn!("browser pairings file unreadable ({:?})", e.kind());
                Vec::new()
            }
        }
    }

    pub(super) fn get(&self, id: &PairingId) -> Option<PairingRecord> {
        self.list().into_iter().find(|r| r.pairing_id == *id)
    }

    pub(super) fn add(&self, record: PairingRecord) -> anyhow::Result<()> {
        self.modify(|pairings| {
            pairings.retain(|r| r.pairing_id != record.pairing_id);
            pairings.push(record);
            true
        })
        .map(|_| ())
    }

    pub(super) fn touch(&self, id: &PairingId, now: &str) -> anyhow::Result<()> {
        self.modify(|pairings| {
            let Some(record) = pairings.iter_mut().find(|r| r.pairing_id == *id) else {
                return false;
            };
            record.last_seen = now.to_string();
            true
        })
        .map(|_| ())
    }

    pub(super) fn remove(&self, id: &PairingId) -> anyhow::Result<bool> {
        self.modify(|pairings| {
            let before = pairings.len();
            pairings.retain(|r| r.pairing_id != *id);
            pairings.len() != before
        })
    }

    fn modify(&self, change: impl FnOnce(&mut Vec<PairingRecord>) -> bool) -> anyhow::Result<bool> {
        if let Some(dir) = self.path.parent() {
            speedwave_fs::ensure_owner_only_dir(dir)?;
        }
        speedwave_fs::with_file_lock_in(&self.lock, || {
            let mut pairings = self.list();
            if !change(&mut pairings) {
                return Ok(false);
            }
            let text = serde_json::to_string_pretty(&PairingsFile { pairings })?;
            speedwave_fs::write_restricted_file_atomic(&self.path, &text)?;
            Ok(true)
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StartError {
    Busy,
    RateLimited,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ConfirmError {
    NoWindow,
    NotReady,
    WrongCode,
}

pub(super) struct Confirmed {
    pub(super) record: PairingRecord,
    pub(super) decided: oneshot::Sender<bool>,
}

struct Exchange {
    id: u64,
    offer: Option<Offer>,
}

struct Offer {
    code: String,
    record: PairingRecord,
    decided: oneshot::Sender<bool>,
}

struct Window {
    expires: Instant,
    exchange: Option<Exchange>,
}

#[derive(Default)]
pub(super) struct PairingWindows {
    open: Option<Window>,
    failures: VecDeque<Instant>,
    next_exchange: u64,
}

impl PairingWindows {
    pub(super) fn start(&mut self, now: Instant) -> Result<Instant, StartError> {
        self.expire(now);
        if self.open.is_some() {
            return Err(StartError::Busy);
        }
        while self
            .failures
            .front()
            .is_some_and(|at| now.duration_since(*at) >= FAILURE_PERIOD)
        {
            self.failures.pop_front();
        }
        if self.failures.len() >= MAX_FAILED_WINDOWS {
            return Err(StartError::RateLimited);
        }
        let expires = now + WINDOW;
        self.open = Some(Window {
            expires,
            exchange: None,
        });
        Ok(expires)
    }

    pub(super) fn remaining(&mut self, now: Instant) -> Option<Duration> {
        self.expire(now);
        self.open
            .as_ref()
            .map(|w| w.expires.saturating_duration_since(now))
    }

    pub(super) fn offered_origin(&self) -> Option<&str> {
        let window = self.open.as_ref()?;
        let offer = window.exchange.as_ref()?.offer.as_ref()?;
        Some(&offer.record.origin)
    }

    pub(super) fn begin_exchange(&mut self, now: Instant) -> Option<u64> {
        self.expire(now);
        let window = self.open.as_mut()?;
        if window.exchange.is_some() {
            return None;
        }
        self.next_exchange += 1;
        let id = self.next_exchange;
        window.exchange = Some(Exchange { id, offer: None });
        Some(id)
    }

    pub(super) fn offer(
        &mut self,
        now: Instant,
        exchange: u64,
        code: String,
        record: PairingRecord,
    ) -> Option<(oneshot::Receiver<bool>, Instant)> {
        self.expire(now);
        let window = self.open.as_mut()?;
        let current = window.exchange.as_mut().filter(|e| e.id == exchange)?;
        let (decided, receiver) = oneshot::channel();
        current.offer = Some(Offer {
            code,
            record,
            decided,
        });
        Some((receiver, window.expires))
    }

    pub(super) fn confirm(&mut self, now: Instant, code: &str) -> Result<Confirmed, ConfirmError> {
        self.expire(now);
        let window = self.open.as_mut().ok_or(ConfirmError::NoWindow)?;
        let offered = window
            .exchange
            .as_ref()
            .and_then(|e| e.offer.as_ref())
            .ok_or(ConfirmError::NotReady)?;
        let matches = constant_time_eq(code, &offered.code);
        let Some(Window {
            exchange: Some(Exchange {
                offer: Some(offer), ..
            }),
            ..
        }) = self.open.take()
        else {
            return Err(ConfirmError::NotReady);
        };
        if matches {
            Ok(Confirmed {
                record: offer.record,
                decided: offer.decided,
            })
        } else {
            let _ = offer.decided.send(false);
            self.failures.push_back(now);
            Err(ConfirmError::WrongCode)
        }
    }

    pub(super) fn abandon(&mut self, now: Instant, exchange: u64) {
        let current = self
            .open
            .as_ref()
            .and_then(|w| w.exchange.as_ref())
            .is_some_and(|e| e.id == exchange);
        if current {
            self.open = None;
            self.failures.push_back(now);
        }
    }

    fn expire(&mut self, now: Instant) {
        if self.open.as_ref().is_some_and(|w| now >= w.expires) {
            self.open = None;
            self.failures.push_back(now);
        }
    }
}

mod hex_digest {
    use super::{Deserialize, Deserializer, Digest, Serializer};

    pub(super) fn serialize<S: Serializer>(
        digest: &Digest,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&speedwave_crypto::hex_encode(digest.as_bytes()))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Digest, D::Error> {
        let text = String::deserialize(deserializer)?;
        speedwave_crypto::hex_decode(&text)
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .map(Digest::new)
            .ok_or_else(|| serde::de::Error::custom("t_pair is not 32 bytes of hex"))
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "test assertions may unwrap freely")]
pub(super) mod tests {
    use super::*;
    use speedwave_browser_protocol::BrowserBrand;

    pub(in crate::browser) fn record(id: u8) -> PairingRecord {
        PairingRecord {
            pairing_id: PairingId::new([id; 16]),
            ext_install_id: InstallId::new("0b6f9c1e-8d2a-4f3b-9c7d-5e6f7a8b9c0d").unwrap(),
            origin: "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/".into(),
            label: "Work".into(),
            browser: BrowserInfo {
                brand: BrowserBrand::new("Google Chrome").unwrap(),
                major: 140,
            },
            ext_pub: PublicKey::new([4; 65]),
            t_pair: Digest::new([0xab; 32]),
            created: "2026-12-10T08:00:00.000Z".into(),
            last_seen: "2026-12-10T08:00:00.000Z".into(),
        }
    }

    #[test]
    fn the_store_adds_touches_and_removes_records() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PairingStore::new(tmp.path().join("browser"));
        assert!(store.list().is_empty());
        store.add(record(1)).unwrap();
        store.add(record(2)).unwrap();
        store.add(record(1)).unwrap();
        assert_eq!(store.list().len(), 2);
        store
            .touch(&PairingId::new([1; 16]), "2026-12-11T00:00:00.000Z")
            .unwrap();
        assert_eq!(
            store.get(&PairingId::new([1; 16])).unwrap().last_seen,
            "2026-12-11T00:00:00.000Z"
        );
        assert!(store.remove(&PairingId::new([1; 16])).unwrap());
        assert!(!store.remove(&PairingId::new([1; 16])).unwrap());
        assert_eq!(store.list(), vec![record(2)]);
    }

    #[test]
    fn concurrent_adds_and_touches_lose_no_record() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("browser");
        PairingStore::new(dir.clone()).add(record(1)).unwrap();
        let barrier = std::sync::Barrier::new(16);
        std::thread::scope(|scope| {
            for i in 0..16u8 {
                let (dir, barrier) = (dir.clone(), &barrier);
                scope.spawn(move || {
                    let store = PairingStore::new(dir);
                    barrier.wait();
                    if i % 2 == 0 {
                        store.add(record(i + 2)).unwrap();
                    } else {
                        for _ in 0..5 {
                            store
                                .touch(
                                    &PairingId::new([1; 16]),
                                    &format!("2026-12-11T00:00:0{i}.000Z"),
                                )
                                .unwrap();
                        }
                    }
                });
            }
        });
        let ids: std::collections::BTreeSet<String> = PairingStore::new(dir.clone())
            .list()
            .into_iter()
            .map(|r| r.pairing_id.to_text())
            .collect();
        let expected = std::iter::once(1)
            .chain((0..16u8).filter(|i| i % 2 == 0).map(|i| i + 2))
            .map(|id| PairingId::new([id; 16]).to_text())
            .collect();
        assert_eq!(ids, expected);
        assert!(dir.join(PAIRINGS_LOCK_FILE).exists());
    }

    #[test]
    fn the_file_holds_t_pair_as_hex_and_no_key() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PairingStore::new(tmp.path().join("browser"));
        store.add(record(1)).unwrap();
        let text = std::fs::read_to_string(tmp.path().join("browser/pairings.json")).unwrap();
        assert!(text.contains(&"ab".repeat(32)));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let keys: Vec<&String> = value["pairings"][0].as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "browser",
                "created",
                "ext_install_id",
                "ext_pub",
                "label",
                "last_seen",
                "origin",
                "pairing_id",
                "t_pair"
            ]
        );
    }

    #[test]
    fn a_damaged_file_reads_as_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("browser");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(PAIRINGS_FILE), "{not json").unwrap();
        assert!(PairingStore::new(dir).list().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        PairingStore::new(tmp.path().join("browser"))
            .add(record(1))
            .unwrap();
        let mode = std::fs::metadata(tmp.path().join("browser/pairings.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    fn offered(windows: &mut PairingWindows, now: Instant, code: &str) -> oneshot::Receiver<bool> {
        let exchange = windows.begin_exchange(now).unwrap();
        windows
            .offer(now, exchange, code.into(), record(1))
            .unwrap()
            .0
    }

    #[test]
    fn one_window_at_a_time_and_it_ends_after_120_seconds() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        assert_eq!(windows.start(t0), Ok(t0 + WINDOW));
        assert_eq!(windows.start(t0), Err(StartError::Busy));
        assert_eq!(
            windows.remaining(t0 + Duration::from_secs(20)),
            Some(Duration::from_secs(100))
        );
        assert_eq!(windows.remaining(t0 + WINDOW), None);
        assert!(windows.start(t0 + WINDOW).is_ok());
    }

    #[test]
    fn the_origin_of_the_offer_is_known_only_while_the_code_waits() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        windows.start(t0).unwrap();
        assert_eq!(windows.offered_origin(), None);
        let exchange = windows.begin_exchange(t0).unwrap();
        assert_eq!(windows.offered_origin(), None, "no offer yet");
        windows
            .offer(t0, exchange, "012345".into(), record(1))
            .unwrap();
        assert_eq!(
            windows.offered_origin(),
            Some("chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/")
        );
        windows.confirm(t0, "012345").unwrap();
        assert_eq!(windows.offered_origin(), None);
    }

    #[test]
    fn the_right_code_hands_over_the_record_and_closes_the_window() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        windows.start(t0).unwrap();
        let mut decided = offered(&mut windows, t0, "012345");
        let confirmed = windows.confirm(t0, "012345").unwrap();
        assert_eq!(confirmed.record, record(1));
        confirmed.decided.send(true).unwrap();
        assert_eq!(decided.try_recv(), Ok(true));
        assert_eq!(windows.remaining(t0), None);
        assert_eq!(
            windows.confirm(t0, "012345").err(),
            Some(ConfirmError::NoWindow)
        );
    }

    #[test]
    fn a_wrong_code_ends_the_window_as_failed() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        windows.start(t0).unwrap();
        let mut decided = offered(&mut windows, t0, "012345");
        assert_eq!(
            windows.confirm(t0, "012346").err(),
            Some(ConfirmError::WrongCode)
        );
        assert_eq!(decided.try_recv(), Ok(false));
        assert_eq!(windows.remaining(t0), None);
        assert_eq!(windows.failures.len(), 1);
    }

    #[test]
    fn a_code_before_the_offer_is_not_ready_and_keeps_the_window() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        assert_eq!(
            windows.confirm(t0, "000000").err(),
            Some(ConfirmError::NoWindow)
        );
        windows.start(t0).unwrap();
        assert_eq!(
            windows.confirm(t0, "000000").err(),
            Some(ConfirmError::NotReady)
        );
        windows.begin_exchange(t0).unwrap();
        assert_eq!(
            windows.confirm(t0, "000000").err(),
            Some(ConfirmError::NotReady)
        );
        assert!(windows.remaining(t0).is_some());
    }

    #[test]
    fn one_exchange_per_window() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        assert_eq!(windows.begin_exchange(t0), None);
        windows.start(t0).unwrap();
        let first = windows.begin_exchange(t0).unwrap();
        assert_eq!(windows.begin_exchange(t0), None);
        windows.abandon(t0, first + 1);
        assert!(windows.remaining(t0).is_some());
        windows.abandon(t0, first);
        assert_eq!(windows.remaining(t0), None);
        assert_eq!(windows.failures.len(), 1);
    }

    #[test]
    fn five_failed_or_expired_windows_in_an_hour_block_the_next_one() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        let mut now = t0;
        for i in 0..5 {
            windows.start(now).unwrap();
            if i % 2 == 0 {
                now += WINDOW;
                assert_eq!(windows.remaining(now), None);
            } else {
                let _decided = offered(&mut windows, now, "111111");
                assert!(windows.confirm(now, "222222").is_err());
            }
        }
        assert_eq!(windows.start(now), Err(StartError::RateLimited));
        assert!(windows.start(now + FAILURE_PERIOD).is_ok());
    }

    #[test]
    fn a_confirmed_window_does_not_count_as_failed() {
        let mut windows = PairingWindows::default();
        let t0 = Instant::now();
        for _ in 0..6 {
            windows.start(t0).unwrap();
            let _decided = offered(&mut windows, t0, "123456");
            windows.confirm(t0, "123456").unwrap();
        }
        assert!(windows.failures.is_empty());
    }
}
