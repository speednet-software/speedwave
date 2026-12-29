use super::command::SlashCommand;
use super::session::list_in_short_lived_adapter;
use super::types::{OperationError, OperationFailure};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

const FOUND_FRESH_FOR: Duration = Duration::from_secs(10 * 60);
const FAILED_FRESH_FOR: Duration = Duration::from_secs(30);

type Listing = Result<Vec<SlashCommand>, OperationError>;

static LISTINGS: LazyLock<Listings> = LazyLock::new(Listings::default);

/// The commands the harness of the project accepts, listed by a short-lived adapter, so it works
/// without a chat session and while one is busy. The answer is cached per project for ten minutes,
/// a failure for thirty seconds, and callers that ask at the same time share one listing.
pub fn list_commands_without_session(
    runtime: &crate::runtime::LockedRuntime,
    project: &str,
) -> Result<Vec<SlashCommand>, OperationError> {
    LISTINGS.list(project, |refresh| {
        list_in_short_lived_adapter(runtime, project, refresh)
    })
}

/// Drops the cached listing of the project, retires a listing in flight for it, and makes the next
/// listing bypass the adapter's own cache.
pub fn invalidate_commands(project: &str) {
    LISTINGS.invalidate(project);
}

#[derive(Default)]
struct Listings {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    entries: HashMap<String, Entry>,
    generations: HashMap<String, u64>,
    in_flight: HashMap<String, Arc<Flight>>,
    refresh_next: HashSet<String>,
}

struct Entry {
    at: Instant,
    result: Listing,
}

struct Flight {
    generation: u64,
    result: Mutex<Option<Listing>>,
    ready: Condvar,
}

enum Role {
    Answered(Listing),
    Leader { flight: Arc<Flight>, refresh: bool },
    Follower(Arc<Flight>),
}

impl Listings {
    pub(super) fn list(&self, project: &str, discover: impl FnOnce(bool) -> Listing) -> Listing {
        match self.role(project) {
            Role::Answered(result) => result,
            Role::Follower(flight) => flight.wait(),
            Role::Leader { flight, refresh } => self.lead(project, &flight, || discover(refresh)),
        }
    }

    pub(super) fn invalidate(&self, project: &str) {
        let mut state = self.lock();
        state.entries.remove(project);
        *state.generations.entry(project.to_string()).or_insert(0) += 1;
        state.refresh_next.insert(project.to_string());
    }

    fn role(&self, project: &str) -> Role {
        let mut state = self.lock();
        let generation = state.generations.get(project).copied().unwrap_or(0);
        let answered = state
            .entries
            .get(project)
            .filter(|e| e.is_fresh(Instant::now()))
            .map(|entry| entry.result.clone());
        match answered {
            Some(result) => Role::Answered(result),
            None => match followed_flight(&state, project, generation) {
                Some(flight) => Role::Follower(flight),
                None => lead_flight(&mut state, project, generation),
            },
        }
    }

    fn lead(&self, project: &str, flight: &Arc<Flight>, run: impl FnOnce() -> Listing) -> Listing {
        let leading = Leading {
            listings: self,
            project,
            flight,
        };
        let result = run();
        leading.finish(&result);
        result
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn followed_flight(state: &State, project: &str, generation: u64) -> Option<Arc<Flight>> {
    state
        .in_flight
        .get(project)
        .filter(|flight| flight.generation == generation)
        .map(Arc::clone)
}

fn lead_flight(state: &mut State, project: &str, generation: u64) -> Role {
    let flight = Arc::new(Flight {
        generation,
        result: Mutex::new(None),
        ready: Condvar::new(),
    });
    state
        .in_flight
        .insert(project.to_string(), Arc::clone(&flight));
    let refresh = state.refresh_next.remove(project);
    Role::Leader { flight, refresh }
}

fn unfinished() -> Listing {
    Err(OperationError::new(
        OperationFailure::Unavailable,
        "the command listing did not finish",
    ))
}

struct Leading<'a> {
    listings: &'a Listings,
    project: &'a str,
    flight: &'a Arc<Flight>,
}

impl Leading<'_> {
    fn finish(&self, result: &Listing) {
        {
            let mut state = self.listings.lock();
            let current = state.generations.get(self.project).copied().unwrap_or(0);
            if current == self.flight.generation {
                state.entries.insert(
                    self.project.to_string(),
                    Entry {
                        at: Instant::now(),
                        result: result.clone(),
                    },
                );
            }
        }
        self.flight.deliver(result.clone());
    }
}

impl Drop for Leading<'_> {
    fn drop(&mut self) {
        self.flight.deliver(unfinished());
        let mut state = self.listings.lock();
        if state
            .in_flight
            .get(self.project)
            .is_some_and(|flight| Arc::ptr_eq(flight, self.flight))
        {
            state.in_flight.remove(self.project);
        }
    }
}

impl Flight {
    fn deliver(&self, result: Listing) {
        let mut slot = self.result.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(result);
        }
        self.ready.notify_all();
    }

    fn wait(&self) -> Listing {
        let slot = self.result.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = self
            .ready
            .wait_while(slot, |result| result.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        slot.clone().unwrap_or_else(unfinished)
    }
}

impl Entry {
    fn is_fresh(&self, now: Instant) -> bool {
        let limit = if self.result.is_ok() {
            FOUND_FRESH_FOR
        } else {
            FAILED_FRESH_FOR
        };
        now.saturating_duration_since(self.at) < limit
    }
}

#[cfg(test)]
#[expect(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test assertions may unwrap, expect and panic freely"
)]
mod tests {
    use super::super::command::SlashKind;
    use super::*;
    use crate::runtime::mock_runtime::MockRuntimeBuilder;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn command(name: &str) -> SlashCommand {
        SlashCommand {
            name: name.to_string(),
            description: None,
            argument_hint: None,
            kind: SlashKind::Skill,
            plugin: None,
        }
    }

    fn found(name: &str) -> Listing {
        Ok(vec![command(name)])
    }

    fn failed() -> Listing {
        Err(OperationError::new(
            OperationFailure::Unavailable,
            "claude exited without output",
        ))
    }

    fn age(listings: &Listings, project: &str, by: Duration) {
        let mut state = listings.lock();
        let entry = state.entries.get_mut(project).expect("a cached entry");
        entry.at = Instant::now() - by;
    }

    #[test]
    fn a_found_listing_is_served_from_the_cache_for_ten_minutes() {
        let listings = Listings::default();
        let runs = AtomicUsize::new(0);
        let discover = |_| {
            runs.fetch_add(1, Ordering::SeqCst);
            found("review")
        };

        listings.list("acme", discover).unwrap();
        listings.list("acme", discover).unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        age(&listings, "acme", Duration::from_secs(601));
        listings.list("acme", discover).unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failure_is_served_from_the_cache_for_thirty_seconds_only() {
        let listings = Listings::default();
        let runs = AtomicUsize::new(0);
        let discover = |_| {
            runs.fetch_add(1, Ordering::SeqCst);
            failed()
        };

        assert!(listings.list("acme", discover).is_err());
        assert!(listings.list("acme", discover).is_err());
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        age(&listings, "acme", Duration::from_secs(31));
        assert!(listings.list("acme", discover).is_err());
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn each_project_has_its_own_cache() {
        let listings = Listings::default();

        listings.list("acme", |_| found("one")).unwrap();
        let other = listings.list("globex", |_| found("two")).unwrap();

        assert_eq!(other[0].name, "two");
    }

    #[test]
    fn an_invalidated_project_is_listed_again_and_the_adapter_is_told_to_refresh() {
        let listings = Listings::default();
        let asked_to_refresh = Mutex::new(Vec::new());
        let discover = |refresh| {
            asked_to_refresh.lock().unwrap().push(refresh);
            found("review")
        };

        listings.list("acme", discover).unwrap();
        listings.invalidate("acme");
        listings.list("acme", discover).unwrap();
        listings.list("acme", discover).unwrap();

        assert_eq!(*asked_to_refresh.lock().unwrap(), [false, true]);
    }

    #[test]
    fn callers_that_ask_at_the_same_time_share_one_listing() {
        let listings = Arc::new(Listings::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        let leader = {
            let (listings, runs) = (Arc::clone(&listings), Arc::clone(&runs));
            std::thread::spawn(move || {
                listings.list("acme", |_| {
                    runs.fetch_add(1, Ordering::SeqCst);
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    found("review")
                })
            })
        };
        started_rx.recv().unwrap();
        let follower = {
            let (listings, runs) = (Arc::clone(&listings), Arc::clone(&runs));
            std::thread::spawn(move || {
                listings.list("acme", |_| {
                    runs.fetch_add(1, Ordering::SeqCst);
                    found("second run")
                })
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        release_tx.send(()).unwrap();

        assert_eq!(leader.join().unwrap().unwrap()[0].name, "review");
        assert_eq!(follower.join().unwrap().unwrap()[0].name, "review");
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_listing_started_before_an_invalidation_is_not_cached() {
        let listings = Arc::new(Listings::default());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let slow = {
            let listings = Arc::clone(&listings);
            std::thread::spawn(move || {
                listings.list("acme", |_| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    found("old")
                })
            })
        };
        started_rx.recv().unwrap();

        listings.invalidate("acme");
        release_tx.send(()).unwrap();
        slow.join().unwrap().unwrap();

        let fresh = listings.list("acme", |_| found("new")).unwrap();
        assert_eq!(fresh[0].name, "new");
    }

    #[test]
    fn a_leader_that_panics_does_not_leave_followers_waiting() {
        let listings = Arc::new(Listings::default());
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let leader = {
            let listings = Arc::clone(&listings);
            std::thread::spawn(move || {
                listings.list("acme", |_| -> Listing {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    panic!("the listing failed");
                })
            })
        };
        started_rx.recv().unwrap();
        let follower = {
            let listings = Arc::clone(&listings);
            std::thread::spawn(move || listings.list("acme", |_| found("unused")))
        };
        std::thread::sleep(Duration::from_millis(100));
        release_tx.send(()).unwrap();

        assert!(leader.join().is_err());
        let error = follower.join().unwrap().unwrap_err();
        assert_eq!(error.kind(), OperationFailure::Unavailable);
    }

    fn cached(project: &str) -> bool {
        let runs = AtomicUsize::new(0);
        let _ = LISTINGS.list(project, |_| {
            runs.fetch_add(1, Ordering::SeqCst);
            found("review")
        });
        runs.load(Ordering::SeqCst) == 0
    }

    fn fill_the_cache(project: &str) {
        let _ = LISTINGS.list(project, |_| found("review"));
        assert!(cached(project));
    }

    #[test]
    fn a_plain_start_of_the_project_drops_the_cached_listing() {
        let project = "listing-plain-start";
        let (runtime, _handles) = MockRuntimeBuilder::new().build();
        fill_the_cache(project);

        runtime.compose_up(project).unwrap();

        assert!(!cached(project));
    }

    #[test]
    fn a_recreate_of_the_project_drops_the_cached_listing() {
        let project = "listing-recreate";
        let (runtime, _handles) = MockRuntimeBuilder::new().build();
        fill_the_cache(project);

        runtime.compose_up_recreate(project).unwrap();

        assert!(!cached(project));
    }

    #[test]
    fn a_restart_of_the_claude_service_drops_the_cached_listing_and_another_service_does_not() {
        let project = "listing-service";
        let (runtime, _handles) = MockRuntimeBuilder::new().build();
        fill_the_cache(project);

        runtime.compose_up_service(project, "proxy").unwrap();
        assert!(cached(project));

        runtime
            .compose_up_service(project, crate::consts::CLAUDE_COMPOSE_SERVICE)
            .unwrap();
        assert!(!cached(project));
    }

    #[test]
    fn a_start_that_migrates_the_network_drops_the_cached_listing() {
        let project = "listing-migration";
        let office = crate::compose::egress_less_network_names(project).remove(0);
        let data_dir = tempfile::tempdir().unwrap();
        let path = crate::compose::compose_output_path_in(data_dir.path(), project).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            format!(
                "services: {{}}\nnetworks:\n  main:\n    driver: bridge\n  {office}:\n    name: {office}\n    external: true\n"
            ),
        )
        .unwrap();
        let (runtime, handles) = MockRuntimeBuilder::new()
            .with_data_dir(data_dir.path())
            .with_existing_network(&crate::compose::legacy_compose_network_name(
                project, &office,
            ))
            .build();
        fill_the_cache(project);

        runtime.compose_up(project).unwrap();

        assert!(handles.was_recreated());
        assert!(!cached(project));
    }
}
