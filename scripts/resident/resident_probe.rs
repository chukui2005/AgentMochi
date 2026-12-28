//! Headless MonitorService harness. Run only through benchmark.py.
use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{coordination, monitor::MonitorService};
use agentmochi_windows::TrayBackground;
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct NoNetwork(AtomicUsize);

impl Transport for NoNetwork {
    fn get(&self, _: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(TransportError::Network)
    }
}

fn check_root(root: &Path) {
    assert!(coordination::load_authorizations_strict(root).is_some_and(|a| a.is_empty()));
    assert!(!coordination::auth_path(root).try_exists().unwrap());
    assert_eq!(
        fs::read(root.join("updates.json")).unwrap(),
        br#"{"automatic":false}"#
    );
}

fn fixture() -> PathBuf {
    let base = PathBuf::from(env::var_os("APPDATA").expect("use benchmark.py"));
    let token = env::var("MOCHI_RESIDENT_FIXTURE").expect("use benchmark.py");
    assert!(base.is_absolute() && token.len() == 32);
    assert!(
        base.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("mochi-resident-")
    );
    assert_eq!(base, env::current_dir().unwrap());
    assert_eq!(fs::read_to_string(base.join(".fixture")).unwrap(), token);
    let root = base.join("AgentMochi");
    check_root(&root);
    root
}

fn main() {
    let root = fixture();
    let offline = Arc::new(NoNetwork::default());
    let start = Instant::now();
    let mut service = match env::args().nth(1).as_deref() {
        None => MonitorService::new(root.clone()),
        Some("--offline-transport") => {
            MonitorService::with_transport(root.clone(), offline.clone())
        }
        _ => panic!("unknown transport option"),
    };

    let (tx, rx) = mpsc::sync_channel(1);
    service.start_with_first_panel(Box::new(move || {
        let _ = tx.send(start.elapsed());
    }));
    let first = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("first-panel timeout");
    let mut polls = 0_u32;
    let read_panel =
        || {
            let panel = service.panel();
            assert_eq!(panel.rows.len(), 9);
            assert!(panel.rows.iter().all(|row| row.account.enabled
                && row.account.alias == format!("Local {}", row.account.id)));
            panel
                .rows
                .iter()
                .filter(|row| !row.hover.readings.is_empty())
                .count()
        };
    let readings = read_panel();
    println!(
        r#"{{"first_panel_ms":{:.3},"accounts":9,"hover_accounts":{readings}}}"#,
        first.as_secs_f64() * 1000.0
    );
    io::stdout().flush().unwrap();
    // The sampler stands in for the tray. No window, tray mutex or controller thread.
    for line in io::stdin().lines() {
        match line.unwrap().as_str() {
            "poll" => {
                std::hint::black_box(read_panel());
                std::hint::black_box(service.settings());
                assert!(service.take_events().is_empty());
                polls += 1;
            }
            "stop" => break,
            _ => panic!("invalid input"),
        }
    }
    let accounts = service.panel().rows;
    let start = Instant::now();
    service.stop();
    let stop_ms = start.elapsed().as_secs_f64() * 1000.0;
    check_root(&root);
    assert_eq!(offline.0.load(Ordering::Relaxed), 0);
    let cached = accounts
        .iter()
        .filter(|row| {
            let a = &row.account;
            if a.id == 3 {
                agentmochi_cli::claude::load_claude_sample(&root, a.id).is_some()
            } else {
                agentmochi_cli::cache::read_snapshot(&root, a.provider, a.id).is_some()
            }
        })
        .count();
    assert_eq!(cached, 6, "fixture snapshot validation failed");
    println!(r#"{{"stop_ms":{stop_ms:.3},"panel_polls":{polls}}}"#);
}
