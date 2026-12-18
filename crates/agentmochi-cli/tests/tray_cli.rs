//! 托盘参数边界：不实际启动托盘、不访问注册表。

use std::process::Command;

#[test]
fn no_args_and_help_keep_existing_usage_behavior() {
    let binary = env!("CARGO_BIN_EXE_agentmochi");
    let no_args = Command::new(binary).env_remove("APPDATA").output().unwrap();
    let help = Command::new(binary)
        .env_remove("APPDATA")
        .arg("--help")
        .output()
        .unwrap();
    assert_eq!(no_args.status.code(), Some(0));
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(no_args.stdout, help.stdout);
    let text = String::from_utf8(no_args.stdout).unwrap();
    assert!(text.contains("agentmochi --version"));
    assert!(text.contains("agentmochi status --json"));
    assert!(text.contains("agentmochi tray"));
    assert!(text.contains("托盘入口"));
}

#[test]
fn tray_rejects_extra_arguments_without_starting() {
    let tmp = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_agentmochi"))
        .env("APPDATA", tmp.path())
        .args(["tray", "extra"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("AgentMochi • Windows"));
    assert!(!tmp.path().join("AgentMochi").exists());
}
