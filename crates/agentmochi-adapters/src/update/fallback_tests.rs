use super::*;
use std::sync::atomic::Ordering;

const LIMIT: Issue = Issue::RateLimited(Some(1234));
const FALLBACK_FAILED: Issue = Issue::FallbackUnavailable(Some(1234));
fn redirect(target: &str) -> Result<Reply<&'static [u8]>> {
    Ok(Reply {
        status: 302,
        size: None,
        target: Some(target.into()),
        body: &[],
    })
}

#[test]
fn only_a_feed_limit_uses_the_permalink_and_pins_both_requests() {
    let feed = format!(r#"{{"tag_name":"v{CURRENT}","draft":false,"prerelease":false}}"#);
    let base = format!("{ASSETS}/v{CURRENT}");
    let manifest = format!("{base}/stable.json");
    let sig = format!("{base}/stable.sig");
    for result in [
        latest(feed.as_bytes()),
        Err(LIMIT),
        Err(Issue::RateLimited(None)),
    ] {
        let mut seen = vec![];
        let limited = result.is_err();
        let (tag, untrusted) = resolve(result, &AtomicBool::new(false), |url, left| {
            assert!(left <= Duration::from_secs(15));
            seen.push(url.to_string());
            if url.as_str() == LATEST_MANIFEST {
                return redirect(&manifest);
            }
            let bytes: &[u8] = if url.as_str() == manifest {
                b"{}"
            } else {
                &[0; 64]
            };
            Ok(Reply {
                status: 200,
                size: None,
                target: None,
                body: bytes,
            })
        })
        .unwrap();
        let mut expected = vec![manifest.as_str(), sig.as_str()];
        if limited {
            expected.insert(0, LATEST_MANIFEST);
        }
        assert_eq!(seen, expected);
        assert_eq!(tag, CURRENT);
        // The redirect never authorizes the response. Only the core verifies the pair.
        assert_eq!(untrusted.verified().unwrap_err(), Issue::Signature);
    }
}

#[test]
fn a_blocked_or_bad_feed_is_not_a_signal_to_try_another_source() {
    for issue in [
        Issue::Forbidden,
        Issue::Cancelled,
        Issue::Location,
        Issue::Network,
        Issue::NotFound,
    ] {
        assert_eq!(
            resolve::<&[u8]>(Err(issue), &AtomicBool::new(false), |_, _| panic!()).unwrap_err(),
            issue
        );
    }
    for text in [
        "{}",
        r#"{"tag_name":"v1.0.0","draft":false,"prerelease":true}"#,
    ] {
        assert!(
            resolve::<&[u8]>(
                latest(text.as_bytes()),
                &AtomicBool::new(false),
                |_, _| panic!()
            )
            .is_err()
        );
    }
}

#[test]
fn asset_errors_do_not_restart_discovery_or_hide_verification_problems() {
    let cancel = AtomicBool::new(false);
    let feed = format!(r#"{{"tag_name":"v{CURRENT}","draft":false,"prerelease":false}}"#);
    let manifest = format!("{ASSETS}/v{CURRENT}/stable.json");
    let first = resolve::<&[u8]>(latest(feed.as_bytes()), &cancel, |url, _| {
        assert_eq!(url.as_str(), manifest);
        Err(LIMIT)
    });
    assert_eq!(first.unwrap_err(), LIMIT);
    for (error, expected) in [
        (Issue::Network, FALLBACK_FAILED),
        (Issue::NotFound, FALLBACK_FAILED),
        (Issue::RateLimited(None), LIMIT),
        (Issue::RateLimited(Some(321)), Issue::RateLimited(Some(321))),
        (
            Issue::RateLimited(Some(9000)),
            Issue::RateLimited(Some(9000)),
        ),
        (Issue::Forbidden, Issue::Forbidden),
        (Issue::Cancelled, Issue::Cancelled),
        (Issue::Location, Issue::Location),
    ] {
        let mut calls = 0;
        let result = resolve(Err(LIMIT), &cancel, |url, _| {
            calls += 1;
            if calls == 1 {
                return redirect(&manifest);
            }
            assert_eq!(url.as_str(), manifest);
            Err(error)
        });
        assert_eq!(calls, 2);
        assert_eq!(result.unwrap_err(), expected);
    }
}

#[test]
fn no_silent_acceptance_of_an_unpinned_or_oversize_body() {
    let manifest = format!("{ASSETS}/v{CURRENT}/stable.json");
    const OVERSIZE: &[u8] = &[0; MANIFEST_LIMIT as usize + 1];
    for (redirected, expected) in [(false, Issue::Location), (true, Issue::Manifest)] {
        let mut calls = 0;
        let result = resolve(Err(LIMIT), &AtomicBool::new(false), |url, _| {
            calls += 1;
            if redirected && url.as_str() == LATEST_MANIFEST {
                return redirect(&manifest);
            }
            Ok(Reply {
                status: 200,
                target: None,
                body: OVERSIZE,
                size: None,
            })
        });
        assert_eq!(result.unwrap_err(), expected);
        assert_eq!(calls, if redirected { 2 } else { 1 });
    }
}

#[test]
fn an_untrusted_or_ambiguous_redirect_stops_before_the_next_request() {
    let valid = format!("{ASSETS}/v{CURRENT}/stable.json");
    for target in [
        valid.replace("https:", "http:"),
        valid.replace("github.com", "github.com.other.test"),
        valid.replace("github.com", "user@github.com"),
        valid.replace("github.com", "github.com:8080"),
        valid.replace("AgentMochi", "other"),
        valid.replace("stable.json", "stable.sig"),
        format!("{valid}?next=a"),
        format!("{valid}#a"),
        format!("{ASSETS}/v1.2.3-rc/stable.json"),
        format!("{ASSETS}/v1.2.3/../v1.2.4/stable.json"),
        format!("{ASSETS}/v1.2.3%2Fother/stable.json"),
        "https://release-assets.githubusercontent.com/file".into(),
        LATEST_MANIFEST.into(),
    ] {
        let err = resolve(Err(LIMIT), &AtomicBool::new(false), |url, _| {
            assert_eq!(url.as_str(), LATEST_MANIFEST);
            redirect(&target)
        })
        .unwrap_err();
        assert!(matches!(err, Issue::Location | Issue::Manifest), "{target}");
    }
}

#[test]
fn cancelling_during_an_asset_request_takes_priority_over_transport_failure() {
    let cancel = AtomicBool::new(false);
    let manifest = format!("{ASSETS}/v{CURRENT}/stable.json");
    let result = resolve(Err(LIMIT), &cancel, |url, _| {
        if url.as_str() == LATEST_MANIFEST {
            return redirect(&manifest);
        }
        assert_eq!(url.as_str(), manifest);
        cancel.store(true, Ordering::Relaxed);
        Err(Issue::Network)
    });
    assert_eq!(result.unwrap_err(), Issue::Cancelled);
}

#[test]
fn fallback_stops_on_cancellation_or_downgrade_and_preserves_wait_on_network_failure() {
    let cancel = AtomicBool::new(false);
    let result = resolve(Err(LIMIT), &cancel, |_, _| {
        redirect(&format!("{ASSETS}/v0.0.1/stable.json"))
    });
    assert_eq!(result.unwrap_err(), Issue::Downgrade);
    let mut calls = 0;
    let result = resolve::<&[u8]>(Err(LIMIT), &cancel, |_, _| {
        calls += 1;
        Err(Issue::Network)
    });
    assert_eq!(result.unwrap_err(), FALLBACK_FAILED);
    assert_eq!(calls, 1);
    let result = resolve(Err(LIMIT), &cancel, |_, _| {
        cancel.store(true, Ordering::Relaxed);
        redirect(&format!("{ASSETS}/v{CURRENT}/stable.json"))
    });
    assert_eq!(result.unwrap_err(), Issue::Cancelled);
    assert_eq!(
        resolve::<&[u8]>(Err(LIMIT), &cancel, |_, _| panic!()).unwrap_err(),
        Issue::Cancelled
    );
}
