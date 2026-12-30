use super::*;

fn failure() -> Discovered {
    Err(OperationError {
        code: OperationErrorCode::Timeout,
        message: "no init event within 60 s".to_string(),
    })
}

#[test]
fn the_first_request_starts_a_discovery_and_the_next_one_waits_for_it() {
    let mut cache = CommandCache::default();
    let now = Instant::now();

    assert!(matches!(
        cache.request("r-1".to_string(), now, false),
        Lookup::Wait { start: true }
    ));
    assert!(matches!(
        cache.request("r-2".to_string(), now, false),
        Lookup::Wait { start: false }
    ));
    assert_eq!(cache.finish(Ok(Vec::new()), now), vec!["r-1", "r-2"]);
}

#[test]
fn a_found_list_is_answered_from_the_cache_until_it_is_ten_minutes_old() {
    let mut cache = CommandCache::default();
    let now = Instant::now();
    cache.request("r-1".to_string(), now, false);
    cache.finish(Ok(Vec::new()), now);

    assert!(matches!(
        cache.request("r-2".to_string(), now + Duration::from_secs(599), false),
        Lookup::Answer(Ok(_))
    ));
    assert!(matches!(
        cache.request("r-3".to_string(), now + Duration::from_secs(601), false),
        Lookup::Wait { start: true }
    ));
}

#[test]
fn a_failure_is_answered_from_the_cache_for_thirty_seconds_only() {
    let mut cache = CommandCache::default();
    let now = Instant::now();
    cache.request("r-1".to_string(), now, false);
    cache.finish(failure(), now);

    assert!(matches!(
        cache.request("r-2".to_string(), now + Duration::from_secs(29), false),
        Lookup::Answer(Err(_))
    ));
    assert!(matches!(
        cache.request("r-3".to_string(), now + Duration::from_secs(31), false),
        Lookup::Wait { start: true }
    ));
}

#[test]
fn a_request_made_after_a_discovery_ended_is_not_answered_with_the_waiters_of_the_last_one() {
    let mut cache = CommandCache::default();
    let now = Instant::now();
    cache.request("r-1".to_string(), now, false);
    cache.finish(failure(), now);
    let later = now + Duration::from_secs(40);

    cache.request("r-2".to_string(), later, false);

    assert_eq!(cache.finish(Ok(Vec::new()), later), vec!["r-2"]);
}

#[test]
fn a_refresh_request_skips_a_fresh_list_and_starts_a_discovery() {
    let mut cache = CommandCache::default();
    let now = Instant::now();
    cache.request("r-1".to_string(), now, false);
    cache.finish(Ok(Vec::new()), now);

    assert!(matches!(
        cache.request("r-2".to_string(), now, true),
        Lookup::Wait { start: true }
    ));
}

#[test]
fn a_refresh_request_waits_for_the_discovery_that_already_runs() {
    let mut cache = CommandCache::default();
    let now = Instant::now();
    cache.request("r-1".to_string(), now, false);

    assert!(matches!(
        cache.request("r-2".to_string(), now, true),
        Lookup::Wait { start: false }
    ));
}
