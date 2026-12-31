use super::*;
const PREFS: &str = "updates.json";
const FAILURE: &str = "updates-error.json";
const PENDING_FAILURE: &str = "updates-error-pending.json";
const DIAGNOSTICS: [&str; 2] = [FAILURE, PENDING_FAILURE];
const API_RETRY: &str = "updates-api-retry";
const DAY: i64 = 86400;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    automatic: bool,
    attempted: Option<i64>,
    checked: Option<i64>,
    offer: Option<Signed>,
}
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Policy {
    Manual,
    Scheduled,
}
#[derive(Debug, Clone)]
pub enum Job {
    View,
    SetAutomatic(bool),
    Check,
    Prepare {
        version: String,
    },
    Download {
        version: String,
        kind: Artifact,
    },
    /// A separate, explicit settings action. Never accept a path from the UI.
    Install {
        version: String,
    },
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Info {
    pub automatic: bool,
    /// Derived from this process and Windows registration, never from a file.
    pub managed: bool,
    pub preparing: bool,
    pub package_error: Option<Issue>,
    pub checked: Option<i64>,
    // Scheduling reserves a daily slot before fetching. Only a matching
    // diagnostic establishes failure, as the attempt might be cancelled.
    pub incomplete: bool,
    pub check_error: Option<Issue>,
    pub latest: Option<String>,
    pub installer_bytes: u64,
    pub portable_bytes: u64,
    pub downloaded: Option<Download>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub path: PathBuf,
    pub kind: Artifact,
}
impl Info {
    pub fn should_prepare(&self) -> bool {
        self.managed && self.automatic && self.newer() && !self.preparing && !self.offer_install()
    }
    pub fn offer_install(&self) -> bool {
        self.managed
            && matches!(
                self.downloaded,
                Some(Download {
                    kind: Artifact::Installer,
                    ..
                })
            )
            && self.newer()
    }
    pub fn newer(&self) -> bool {
        self.latest
            .as_deref()
            .and_then(|s| version(s).ok())
            .is_some_and(|v| version(CURRENT).is_ok_and(|c| v > c))
    }
}
fn read(root: &Path) -> Result<State> {
    let path = root.join(PREFS);
    if !path.try_exists().map_err(|_| Issue::Storage)? {
        return Ok(State::default());
    }
    let s: State =
        serde_json::from_slice(&read_small(&path, 16384)?).map_err(|_| Issue::Storage)?;
    if s.checked.is_some() != s.offer.is_some()
        || s.checked.is_some_and(|n| n < 0)
        || s.attempted.is_some_and(|n| n < 0)
    {
        return Err(Issue::Storage);
    }
    Ok(s)
}
fn info(s: &State) -> Result<Info> {
    info_with(s, &decode(PIN.trim())?)
}
fn info_with(s: &State, public: &[u8]) -> Result<Info> {
    let release = s
        .offer
        .as_ref()
        .map(|raw| raw.cached_with(public))
        .transpose()?
        .flatten();
    view(s, release.as_ref())
}
fn view(s: &State, release: Option<&Release>) -> Result<Info> {
    let mut current = Info {
        automatic: s.automatic,
        checked: s.checked,
        incomplete: s.attempted > s.checked,
        ..Default::default()
    };
    if let Some(r) = release
        && version(r.version())? >= version(CURRENT)?
    {
        current.installer_bytes = r.size(Artifact::Installer);
        current.portable_bytes = r.size(Artifact::Portable);
        current.latest = Some(r.version().to_owned());
    }
    Ok(current)
}
fn lock(root: &Path, file: &str) -> Result<fs::File> {
    fs::create_dir_all(root).map_err(|_| Issue::Storage)?;
    let handle = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(file))
        .map_err(|_| Issue::Storage)?;
    handle.try_lock().map_err(|_| Issue::Busy)?;
    Ok(handle)
}
fn edit(root: &Path, f: impl FnOnce(&mut State) -> Result<()>) -> Result<(State, Info)> {
    let _guard = lock(root, "updates.lock")?;
    let mut state = read(root)?;
    f(&mut state)?;
    let view = info(&state)?;
    let bytes = serde_json::to_vec(&state).map_err(|_| Issue::Storage)?;
    if bytes.len() > 16384 {
        return Err(Issue::Storage);
    }
    crate::config::atomic_write(&root.join(PREFS), &bytes).map_err(|_| Issue::Storage)?;
    Ok((state, view))
}
pub fn load(root: &Path) -> Result<Info> {
    let state = read(root)?;
    Ok(with_error(root, &state, info(&state)?))
}

/// Only the registered desktop app calls this. A previous "off" or unreadable
/// preference must never be interpreted as consent to download.
pub fn initialize_managed(root: &Path) -> Result<()> {
    let path = root.join(PREFS);
    if path.try_exists().map_err(|_| Issue::Storage)? {
        return Ok(());
    }
    let _guard = lock(root, "updates.lock")?;
    if !path.try_exists().map_err(|_| Issue::Storage)? {
        let state = State {
            automatic: true,
            ..Default::default()
        };
        let bytes = serde_json::to_vec(&state).map_err(|_| Issue::Storage)?;
        crate::config::atomic_write(&path, &bytes).map_err(|_| Issue::Storage)?;
    }
    Ok(())
}

/// The tray and the settings process share a single writer for the package.
pub fn download_lock(root: &Path) -> Result<fs::File> {
    lock(root, "updates-download.lock")
}
fn with_error(root: &Path, state: &State, mut view: Info) -> Info {
    // Keep diagnostics separate from the strictly versioned, signed update cache.
    // Older clients can still read the cache after a rollback. Never trust this
    // optional file to choose a release, authorize a request or change consent.
    view.check_error = last_error(root, state);
    view
}
fn matches_attempt(state: &State, attempted: Option<i64>) -> bool {
    // Scheduling reserves a slot before the outcome is known. Cancellation
    // leaves the last completed check after the same successful check intact.
    attempted.is_none_or(|t| t >= 0)
        && (attempted == state.attempted || (state.checked..state.attempted).contains(&attempted))
}
// Retain the three-field format when there is no competing file.
#[derive(Deserialize, Serialize)]
struct Diagnostic(
    Option<i64>,
    Option<i64>,
    Issue,
    #[serde(default, skip_serializing_if = "Option::is_none")] Option<u128>,
);
fn diagnostic(path: &Path) -> Option<Diagnostic> {
    serde_json::from_slice(&read_small(path, 256).ok()?).ok()
}
fn last_error(root: &Path, state: &State) -> Option<Issue> {
    DIAGNOSTICS
        .into_iter()
        .filter_map(|file| diagnostic(&root.join(file)))
        .filter(|Diagnostic(checked, attempted, ..)| {
            *checked == state.checked && matches_attempt(state, *attempted)
        })
        .max_by_key(|Diagnostic(.., order)| *order)
        .map(|Diagnostic(_, _, issue, _)| issue)
}
fn next_order(other: &Path) -> Option<u128> {
    if matches!(other.try_exists(), Ok(false)) {
        return None;
    }
    // A file locked against reads may outlive this write. Use write time
    // even then, advancing past a readable peer if the clock went backwards.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let previous = diagnostic(other).and_then(|Diagnostic(.., order)| order);
    Some(now.max(previous.unwrap_or(0).saturating_add(1)))
}
fn save_error(root: &Path, state: &State, issue: Issue) {
    // The check lock serializes writers. Either file may be readable but
    // locked against replacement or deletion, even on consecutive checks.
    let write = |file, other| {
        let record = Diagnostic(
            state.checked,
            state.attempted,
            issue,
            next_order(&root.join(other)),
        );
        serde_json::to_vec(&record)
            .is_ok_and(|bytes| crate::config::atomic_write(&root.join(file), &bytes).is_ok())
    };
    if write(FAILURE, PENDING_FAILURE) {
        let _ = fs::remove_file(root.join(PENDING_FAILURE));
    } else {
        write(PENDING_FAILURE, FAILURE);
    }
}
fn clear_error(root: &Path) {
    for file in DIAGNOSTICS {
        let _ = fs::remove_file(root.join(file));
    }
}
pub fn selected(root: &Path, expected: &str) -> Result<(Release, Info)> {
    let state = read(root)?;
    let r = state.offer.as_ref().ok_or(Issue::NotFound)?.verified()?;
    r.accepts(expected, CURRENT)?;
    let info = with_error(root, &state, view(&state, Some(&r))?);
    Ok((r, info))
}
pub fn set_automatic(root: &Path, value: bool) -> Result<Info> {
    let (state, view) = edit(root, |s| {
        // A broken signed cache must never prevent revoking consent.
        if s.offer.as_ref().is_some_and(|raw| raw.verified().is_err()) {
            s.offer = None;
            s.checked = None;
            s.attempted = None;
        }
        s.automatic = value;
        Ok(())
    })?;
    Ok(with_error(root, &state, view))
}
fn due(state: &State, now: i64) -> bool {
    state.automatic
        && now >= 0
        && state
            .attempted
            .is_none_or(|t| now.saturating_sub(t) >= DAY || t > now.saturating_add(DAY))
}
pub fn automatic_due(root: &Path, now: i64) -> bool {
    read(root).is_ok_and(|s| due(&s, now) && info(&s).is_ok())
}

/// Called under the update check lock, after consent. A successful fallback
/// clears the check error, but the API can still be limited across restarts.
/// This hint can only defer the feed, never select or authorize a release.
pub fn query_release_tag(
    root: &Path,
    now: impl Fn() -> i64,
    query: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let path = root.join(API_RETRY);
    if let Ok(bytes) = read_small(&path, 20)
        && let Ok(at) = serde_json::from_slice::<i64>(&bytes)
        && valid_retry_deadline(at, now())
    {
        return Err(Issue::RateLimited(Some(at)));
    }
    let result = query();
    if let Err(Issue::RateLimited(Some(at))) = result
        && valid_retry_deadline(at, now())
    {
        let _ = crate::config::atomic_write(&path, at.to_string().as_bytes());
    }
    result
}

/// Only a manual request or an explicitly enabled schedule reaches 'fetch'.
/// The short preference lock is not held during any network access.
pub fn check(
    root: &Path,
    policy: Policy,
    now: i64,
    cancel: &AtomicBool,
    fetch: impl FnOnce() -> Result<(String, Signed)>,
) -> Result<Info> {
    cancelled(cancel)?;
    if policy == Policy::Scheduled && !automatic_due(root, now) {
        return load(root);
    }
    let _checking = lock(root, "updates-check.lock")?;
    let base = read(root)?;
    let previous = match info(&base) {
        // A fresh manual verification can repair a broken cache. It still
        // requires the pinned key and at least the installed version.
        Err(Issue::Signature | Issue::Manifest) if policy == Policy::Manual => Info::default(),
        other => other?,
    };
    if policy == Policy::Scheduled && !due(&base, now) {
        return Ok(with_error(root, &base, previous));
    }
    if now < 0 {
        return Err(Issue::Storage);
    }
    let attempt = if policy == Policy::Scheduled {
        let (reserved, _) = edit(root, |s| {
            if !due(s, now) {
                return Err(Issue::Cancelled);
            }
            s.attempted = Some(now);
            Ok(())
        })?;
        // A large clock correction can put the previous attempt outside the
        // current interval. Rebind only a diagnostic valid for the old state.
        if !matches_attempt(&reserved, base.attempted)
            && let Some(issue) = last_error(root, &base)
        {
            save_error(root, &reserved, issue);
        }
        reserved
    } else {
        base
    };
    cancelled(cancel)?;
    let verified = fetch().and_then(|(tag, raw)| {
        cancelled(cancel)?;
        let release = raw.verified()?;
        release.accepts(&tag, previous.latest.as_deref().unwrap_or(CURRENT))?;
        Ok(raw)
    });
    let raw = verified.inspect_err(|&issue| {
        if issue != Issue::Cancelled && cancelled(cancel).is_ok() {
            save_error(root, &attempt, issue);
        }
    })?;
    let (_, view) = edit(root, |s| {
        cancelled(cancel)?;
        if policy == Policy::Scheduled && !s.automatic {
            return Err(Issue::Cancelled);
        }
        s.attempted = Some(now);
        s.checked = Some(now);
        s.offer = Some(raw);
        Ok(())
    })?;
    clear_error(root);
    Ok(view)
}

#[test]
fn only_diagnostics_from_the_current_check_history_are_visible() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let state = State {
        checked: Some(100),
        attempted: Some(200),
        ..Default::default()
    };
    for (checked, attempted, visible) in [
        (100, 100, true),
        (100, 150, true),
        (100, 200, true),
        (100, 201, false),
        (100, 99, false),
        (99, 100, false),
        (99, 200, false),
    ] {
        let data = serde_json::to_vec(&(checked, attempted, Issue::Forbidden)).unwrap();
        fs::write(root.join(FAILURE), data).unwrap();
        let view = with_error(root, &state, Info::default());
        assert_eq!(view.check_error, visible.then_some(Issue::Forbidden));
    }
}

#[test]
fn api_wait_survives_reopening_and_expires_without_changing_the_update_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let now = 1_800_000_000;
    let until = now + 121;
    let limit = Issue::RateLimited(Some(until));
    set_automatic(root, false).unwrap();
    let old_prefs = fs::read(root.join(PREFS)).unwrap();
    assert_eq!(query_release_tag(root, || now, || Err(limit)), Err(limit));
    assert_eq!(
        fs::read_to_string(root.join(API_RETRY)).unwrap(),
        until.to_string()
    );
    assert_eq!(
        query_release_tag(root, || until - 1, || panic!()),
        Err(limit)
    );
    assert_eq!(load(root).unwrap(), Info::default());
    assert_eq!(fs::read(root.join(PREFS)).unwrap(), old_prefs);
    assert!(!automatic_due(root, until));
    assert_eq!(
        query_release_tag(root, || until, || Ok(CURRENT.into())).unwrap(),
        CURRENT
    );
}

#[test]
fn the_longest_valid_wait_starts_at_response_time() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let clock = std::cell::Cell::new(100);
    // Exercise both the read and write bounds across a slow request.
    fs::write(root.join(API_RETRY), b"99").unwrap();
    let until = 104 + crate::scheduler::MAX_RATE_LIMIT_SECONDS;
    let limit = Issue::RateLimited(Some(until));
    let result = query_release_tag(
        root,
        || clock.get(),
        || {
            clock.set(104);
            Err(limit)
        },
    );
    assert_eq!(result, Err(limit));
    assert_eq!(query_release_tag(root, || 105, || panic!()), Err(limit));
}

#[test]
fn bad_or_unwritable_retry_hints_do_not_prevent_discovery() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let file = root.join(API_RETRY);
    for input in [
        "na",
        "100",
        "0",
        "-4",
        "86501",
        "101                     ",
        "9223372036854775807",
    ] {
        fs::write(&file, input).unwrap();
        assert_eq!(
            query_release_tag(root, || 100, || Ok(CURRENT.into())).unwrap(),
            CURRENT
        );
    }
    fs::remove_file(&file).unwrap();
    for failure in [
        Issue::Forbidden,
        Issue::Network,
        Issue::RateLimited(None),
        Issue::RateLimited(Some(86501)),
    ] {
        assert_eq!(
            query_release_tag(root, || 100, || Err(failure)),
            Err(failure)
        );
        assert!(!file.exists());
    }
    fs::create_dir(&file).unwrap();
    let issue = Issue::RateLimited(Some(120));
    assert_eq!(query_release_tag(root, || 100, || Err(issue)), Err(issue));
}

#[test]
fn signed_beta_offer_for_this_build_preserves_consent_without_becoming_a_stable_offer() {
    for automatic in [false, true] {
        let (legacy, key, _) = super::tests::signed_for(CURRENT, "development");
        let mut state = State {
            automatic,
            attempted: Some(100),
            checked: Some(100),
            offer: Some(legacy),
        };
        let view = info_with(&state, &key).unwrap();
        assert_eq!(view.automatic, automatic);
        assert!(view.latest.is_none());
        assert_eq!(view.installer_bytes, 0);
        assert_eq!(due(&state, 100 + DAY), automatic);
        state.offer.as_mut().unwrap().signature[0] ^= 1;
        assert_eq!(info_with(&state, &key), Err(Issue::Signature));
        let (stable, key, _) = super::tests::signed_for(CURRENT, "stable");
        state.offer = Some(stable);
        assert_eq!(
            info_with(&state, &key).unwrap().latest.as_deref(),
            Some(CURRENT)
        );
    }
}
