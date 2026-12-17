use std::process::Command;

#[test]
fn version_matches_package() {
    let output = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        concat!("AgentMochi ", env!("CARGO_PKG_VERSION"))
    );
}

fn cli(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", dir)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn local_config_lifecycle() {
    let tmp = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| cli(tmp.path(), args);
    assert!(run(&["--help"]).status.success());
    assert!(!tmp.path().join("AgentMochi").exists());
    assert!(run(&["config", "init"]).status.success());
    assert!(!run(&["config", "init"]).status.success());
    assert!(run(&["config", "interval", "45"]).status.success());
    assert!(!run(&["config", "interval", "0"]).status.success());
    assert!(
        String::from_utf8(run(&["config", "check"]).stdout)
            .unwrap()
            .contains("45 秒")
    );
    assert!(run(&["config", "restore"]).status.success());
    assert!(
        String::from_utf8(run(&["config", "check"]).stdout)
            .unwrap()
            .contains("180 秒")
    );
}

#[test]
fn noninteractive_credential_operations_are_denied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("AgentMochi");
    let store = agentmochi_core::config::ConfigStore::new(&root);
    store.init().unwrap();
    store
        .update(|cfg| {
            cfg.accounts.push(agentmochi_core::model::Account {
                id: 1,
                alias: "测试".into(),
                enabled: true,
                provider: agentmochi_core::model::Provider::Kimi,
            })
        })
        .unwrap();
    for action in ["set", "check"] {
        let out = cli(tmp.path(), &["credential", action, "1"]);
        assert!(!out.status.success());
        assert!(String::from_utf8(out.stderr).unwrap().contains("已取消"));
    }
    assert!(!root.join("credentials").exists());
    let out = cli(tmp.path(), &["credential", "set", "1", "dummy-secret"]);
    assert!(!out.status.success());
    assert!(
        !String::from_utf8(out.stderr)
            .unwrap()
            .contains("dummy-secret")
    );
}
