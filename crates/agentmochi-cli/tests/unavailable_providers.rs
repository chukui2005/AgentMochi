//! Cursor 与 SiliconFlow 中国站的不可用状态、原因与零请求回归。

use agentmochi_adapters::{Transport, TransportError, TransportRequest, TransportResponse};
use agentmochi_cli::{refresh::run_refresh, status::run_status};
use agentmochi_core::{
    config::ConfigStore,
    model::{Account, Provider},
};
use std::{
    cell::Cell,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

struct CountingTransport(AtomicUsize);

impl Transport for CountingTransport {
    fn get(&self, _request: &TransportRequest<'_>) -> Result<TransportResponse, TransportError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(TransportError::Network)
    }
}

struct NoCodex;

impl agentmochi_cli::codex::CodexConnectionFactory for NoCodex {
    fn connect(
        &self,
        _exe: &Path,
    ) -> Result<Box<dyn agentmochi_cli::codex::CodexConnection>, agentmochi_cli::codex::CodexError>
    {
        Err(agentmochi_cli::codex::CodexError::SpawnFailed)
    }
}

fn setup(dir: &Path) -> (ConfigStore, std::path::PathBuf) {
    let root = dir.join("AgentMochi");
    let store = ConfigStore::new(&root);
    store.init().unwrap();
    store
        .update(|config| {
            config.accounts = vec![
                Account {
                    id: 3,
                    provider: Provider::Cursor,
                    alias: "Cursor 个人".to_owned(),
                    enabled: true,
                },
                Account {
                    id: 4,
                    provider: Provider::Siliconflow,
                    alias: "硅基流动".to_owned(),
                    enabled: true,
                },
            ];
        })
        .unwrap();
    (store, root)
}

#[test]
fn cursor_and_siliconflow_are_explicitly_unsupported_without_any_request() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, root) = setup(tmp.path());
    let transport = CountingTransport(AtomicUsize::new(0));
    let now = Cell::new(1_000_000i64);
    let outcome = run_refresh(
        &root,
        &store,
        None,
        None,
        &transport,
        &|_| false,
        &|_, _| false,
        &NoCodex,
        &|| now.get(),
    )
    .unwrap();
    assert_eq!(transport.0.load(Ordering::SeqCst), 0);
    let report = serde_json::to_value(&outcome.report).unwrap();
    let accounts = report["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 2);
    for account in accounts {
        assert_eq!(account["status"], "unsupported");
        let reason = account["reason"].as_str().unwrap();
        assert!(!reason.is_empty());
        assert!(!reason.contains("http"));
    }
    assert!(
        accounts[0]["reason"]
            .as_str()
            .unwrap()
            .contains("团队 Admin API")
    );
    assert!(
        accounts[1]["reason"]
            .as_str()
            .unwrap()
            .contains("2026-08-14")
    );

    let status = run_status(&root, &store, &|| now.get()).unwrap();
    let value = serde_json::to_value(&status).unwrap();
    assert_eq!(value["accounts"][0]["status"], "unsupported");
    assert!(
        value["accounts"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("团队 Admin API")
    );
    assert_eq!(value["accounts"][1]["status"], "unsupported");
    assert!(
        value["accounts"][1]["reason"]
            .as_str()
            .unwrap()
            .contains("停服")
    );

    // providers 文本记录阻塞原因，不把控制台跳转伪装成接入。
    let providers = agentmochi_cli::addkey::providers_text();
    assert!(providers.contains("团队 Admin API"));
    assert!(providers.contains("2026-08-14"));
    assert!(providers.contains("不轮询旧路径"));

    // 面板给出明确原因，不提供刷新按钮。
    let panel = agentmochi_cli::panel::build_panel(&root, now.get(), "");
    assert!(panel.rows[0].confirmation.is_none());
    let cursor_text = panel.rows[0].lines.join("\n");
    assert!(cursor_text.contains("团队 Admin API"), "{cursor_text}");
    let sf_text = panel.rows[1].lines.join("\n");
    assert!(sf_text.contains("2026-08-14"), "{sf_text}");
}
