mod skin;
use agentmochi_adapters::HttpTransport;
use agentmochi_cli::accounts;
use agentmochi_cli::addkey::{KEY_SERVICE_LIST, is_key_service, providers_text};
use agentmochi_cli::balance::run_balance;
use agentmochi_cli::{
    cache,
    claude::{bridge_sample, read_claude_quota},
    codex::{StdCodexFactory, codex_notice, run_codex_quota},
    copilot::{SdkCopilotRuntime, notice as copilot_notice},
    monitor,
    quota::{QuotaError, now_unix},
    records,
    refresh::{BOUND_RUNTIME_HINT, EMPTY_HINT, load_config, run_refresh_ext, runtime_bound},
    settings as settings_cli,
    status::run_status,
    summary,
};
use agentmochi_core::{
    config::ConfigStore,
    credentials::AuthorizedCredential,
    model::{Account, Provider},
};
use std::{
    env,
    error::Error,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "AgentMochi • Windows
  agentmochi                 打开仪表盘并启动托盘
  agentmochi --version
  agentmochi --icon-license
  agentmochi skin apply <服务> <skin.json> | skin reset <服务>
  agentmochi update check | update verify <directory>
  agentmochi update download <version> <portable|installer>
  agentmochi providers
  agentmochi config init | check | restore
  agentmochi config interval <seconds>
  agentmochi credential set <account-id>
  agentmochi credential check <account-id>
  agentmochi add-key <account-id>
  agentmochi balance <account-id> [--account]
  agentmochi claude-bridge <account-id>
  agentmochi tray --codex-once <account-id> --codex-exe <绝对 codex.exe 路径>
  agentmochi quota <account-id> [--codex-exe <绝对 codex.exe 路径>]
  agentmochi refresh [<account-id>] [--codex-exe <绝对 codex.exe 路径> | --copilot-runtime <绝对 copilot-runtime.exe 路径>]
  agentmochi status --json
  agentmochi monitor enable <account-id>
  agentmochi monitor disable <account-id>
  agentmochi monitor list
  agentmochi history <account-id> --json
  agentmochi diagnostics --json
  agentmochi tray
  agentmochi settings show [--json]
  agentmochi settings set <键> <值>
  agentmochi settings export <文件>
  agentmochi settings import <文件>
  agentmochi settings cleanup
  agentmochi account add <服务> <标签> [--enabled]
  agentmochi account list
  agentmochi account rename <账号 ID> <标签>
  agentmochi account enable <账号 ID>
  agentmochi account disable <账号 ID>
  agentmochi account default <服务> <账号 ID>
  agentmochi account delete <账号 ID>
  agentmochi history clear <账号 ID>
  agentmochi summary show | hide
  agentmochi summary pins [服务名...最多 2 个]
  agentmochi summary urgent <on|off>
  agentmochi summary active-window <1–86400 秒>
  agentmochi summary activity authorize <服务名> <日志文件绝对路径>
  agentmochi summary activity revoke <服务名>
  agentmochi summary activity status [--json]
providers 列出九家服务及支持范围，不需要本地配置。
add-key 仅支持 DeepSeek、Kimi、OpenRouter、智谱 GLM 的已启用账号，复用 credential set 的
DPAPI 保存流程；密钥只在交互终端隐藏输入，不接受命令行或管道传入。
Codex 和 GitHub Copilot 请在设置 → 连接与授权中开启自动监控。已绑定账号在该页选择「立即刷新」，
或用 agentmochi status --json 查看快照。monitor list 和 monitor disable 也适用于这两家。
refresh 默认尝试刷新全部启用账号。未绑定的 Codex 和 GitHub Copilot 可分别指定 --codex-exe
或 --copilot-runtime 的绝对路径并在交互终端确认。Codex 不保存本次额度，Copilot 通过官方 SDK
account.getQuota 查询并保存安全快照。Claude 只重读本地样本，余额与 GLM 逐一授权后各请求一次固定地址。
非交互时不联网、不解密。
status --json 绝对只读：不联网、不读取凭据、不启动进程，只读配置与本地样本/快照。
refresh 与 status 的标准输出为单一 JSON，诊断只写标准错误；退出码 0 成功，
1 全部失败或参数错误，2 部分失败。
balance 仅在该账号启用并经确认后解密本机凭据，向固定官方地址发起一次 HTTPS 请求。
OpenRouter 默认只查 Key 限额，加 --account 才查账户额度，两者互不替代；
其他服务只有账户余额，不接受 --account。
密钥仅在确认后通过终端输入。check 仅验证本机解密，不联网。
claude-bridge 由用户手动加入 Claude Code statusLine，从 stdin 读取有界 JSON，
只保存白名单额度字段且不输出内容。quota 对 Claude 只重读最近样本。未绑定的 Codex 可用 quota
或 tray --codex-once，在交互终端确认当前登录对应别名和绝对 codex.exe 路径后启动一次 app-server，
不保存路径、不读取凭据或日志、不猜测账号身份。其他服务请使用 providers 列出的查询方式。
monitor enable 支持 Claude Code 和上述四家密钥服务，在交互终端说明范围并经确认后启用。
monitor disable 撤销授权，monitor list 查看授权与调度；未授权账号不读取凭据、不联网，
已授权账号按配置间隔采集，429 等待按账号持久化且不能由手动刷新绕过。
tray 启动通知区域托盘入口并在单实例成功后运行已授权账号的后台调度；未授权账号不读取
凭据、不联网，已授权账号按配置间隔采集。
summary 管理任务栏用量的显示、置顶顺序和告急优先。新配置默认显示并开启告急优先。
pins 不带服务名时清空置顶，服务名见 providers。active-window 设置活跃检测的过期时间。
activity authorize 只记录明确授权的本地日志文件路径并仅检查修改时间，不读取正文、不扫描目录；
撤销授权或禁用账号会立即清除相应活跃状态；授权与路径不进入导出包或诊断日志。
settings 保存中英文、提醒阈值、皮肤选择、历史保留期等本地偏好，并导入导出无凭据配置；
导入不会复制凭据、授权、本地路径或登录自启，也不会启用账号。
account 管理本地账号：添加分配永不复用的新 ID，启用默认不授予后台监控；disable 撤销
后台授权并丢弃迟到结果；default 仅切换 AgentMochi 查看账号，不改变第三方登录、配置或计费。
account delete 与 history clear 需要交互确认，删除会清理该账号本地凭据、历史、授权和缓存。
history <账号 ID> --json 与 diagnostics --json 只读本地 SQLite，默认保留历史 30 天、
诊断 7 天，单次最多 500 条；输出重新校验安全字段，不读取凭据或联网。";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn update_error(issue: agentmochi_core::update::Issue) -> String {
    let now = now_unix();
    match issue.retry_at(now).filter(|&at| at > now) {
        Some(at) => {
            let local = agentmochi_ui::time_with_seconds(at);
            format!("{issue} Rate limit resets at {local} (local time).")
        }
        None => issue.to_string(),
    }
}

fn run() -> Result<ExitCode, Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap_or("")).collect();
    match args.as_slice() {
        [] if !cfg!(windows) || env::var_os("APPDATA").is_none() => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            return Ok(ExitCode::SUCCESS);
        }
        ["--icon-license"] => {
            print!(
                "{}",
                include_str!("../../agentmochi-windows/src/marks/LICENSE")
            );
            return Ok(ExitCode::SUCCESS);
        }
        ["--version"] => {
            println!("AgentMochi {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        ["update", "verify", directory] => {
            let version = agentmochi_core::update::verify_directory(Path::new(directory))?;
            println!("AgentMochi {version}: Ed25519 + SHA-256 OK");
            return Ok(ExitCode::SUCCESS);
        }
        ["providers"] => {
            print!("{}", providers_text());
            return Ok(ExitCode::SUCCESS);
        }
        [] | ["tray"] => {
            let background = env::var_os("APPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|base| {
                    Box::new(monitor::MonitorService::new(base.join("AgentMochi")))
                        as Box<dyn agentmochi_windows::TrayBackground>
                });
            if args.is_empty() {
                agentmochi_windows::launch_dashboard(background)?;
            } else {
                agentmochi_windows::run_tray_with(background)?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("APPDATA 路径无效")?;
    let root = base.join("AgentMochi");
    #[cfg(windows)]
    if args.as_slice() == ["--settings-window"] {
        use agentmochi_windows::TrayBackground;
        if io::stdin().is_terminal() || io::stdout().is_terminal() {
            return Err("请通过 AgentMochi 打开设置。".into());
        }
        // This process owns only the form. Never start a second monitor.
        let creator = monitor::MonitorService::new(root.clone())
            .account_creator()
            .ok_or("账号服务不可用")?;
        agentmochi_windows::run_settings_window(
            creator,
            agentmochi_windows::services::Services {
                connector: agentmochi_cli::connections::service(root.clone()),
                statistics: agentmochi_cli::statistics::service(root.clone()),
                updates: agentmochi_cli::updates::service(root.clone()),
                sprites: agentmochi_cli::sprites::service(root.clone()),
                plans: std::sync::Arc::new({
                    let root = root.clone();
                    move |task| agentmochi_core::subscriptions::execute(&root, task)
                }),
                relays: agentmochi_cli::relays::service(root),
            },
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let store = ConfigStore::new(&root);
    match args.as_slice() {
        [
            "update",
            "download",
            version,
            kind @ ("portable" | "installer"),
        ] => {
            use agentmochi_core::update::{Artifact, Job};
            let job = Job::Download {
                version: (*version).to_owned(),
                kind: if *kind == "portable" {
                    Artifact::Portable
                } else {
                    Artifact::Installer
                },
            };
            let state = agentmochi_cli::updates::execute(
                &root,
                job,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .map_err(update_error)?;
            let file = state.downloaded.ok_or("未获得可验证的文件")?.path;
            println!(
                "Verified {}",
                file.file_name().ok_or("无效文件名")?.to_string_lossy()
            );
        }
        ["update", "check"] => {
            let state = agentmochi_cli::updates::execute(
                &root,
                agentmochi_core::update::Job::Check,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .map_err(update_error)?;
            println!(
                "Verified AgentMochi {}",
                state.latest.as_deref().unwrap_or("—")
            );
        }
        ["tray", "--codex-once", id, "--codex-exe", path] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let result = run_codex_quota(
                &store,
                id,
                path,
                &StdCodexFactory,
                &confirm_codex,
                &now_unix,
            )?;
            summary::set_session_quota(&root, result)?;
            agentmochi_windows::run_tray_with(Some(Box::new(monitor::MonitorService::new(root))))?;
            return Ok(ExitCode::SUCCESS);
        }
        ["config", "init"] => {
            store.init()?;
            println!("已创建 {}", store.path().display());
        }
        ["config", "check"] => {
            let cfg = store.load()?;
            println!(
                "配置 v{}，账号 {} 个，刷新间隔 {} 秒",
                cfg.schema_version,
                cfg.accounts.len(),
                cfg.refresh_seconds
            );
        }
        ["config", "interval", value] => {
            let interval = value.parse::<u32>().map_err(|_| "请输入正整数秒数")?;
            store.update(|c| c.refresh_seconds = interval)?;
            println!("刷新间隔已设为 {interval} 秒");
        }
        ["config", "restore"] => {
            store.restore()?;
            println!("已从备份恢复配置");
        }
        ["credential", "set" | "check", id] | ["add-key", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let config = store.load()?;
            let account = config
                .accounts
                .iter()
                .find(|a| a.id == id)
                .ok_or("找不到该账号")?;
            if !account.enabled {
                return Err("账号未启用，未读取或保存凭据".into());
            }
            if !is_key_service(account.provider) {
                return Err(format!(
                    "该服务不使用 API Key（仅支持 {KEY_SERVICE_LIST}），未读取或保存凭据"
                )
                .into());
            }
            if args[1] == "check" {
                let cred = AuthorizedCredential::request(&root, account, |a| {
                    confirm_credential(a, false)
                })?;
                cred.with_secret(|_| ())?;
                println!("本地解密成功，未验证远端授权");
            } else {
                if !confirm_credential(account, true) {
                    return Err("已取消，未访问凭据".into());
                }
                let key = zeroize::Zeroizing::new(rpassword::prompt_password(
                    "输入 API Key（隐藏输入）：",
                )?);
                agentmochi_cli::connections::save_key(&root, &store, account, key).map_err(
                    |state| match state {
                        agentmochi_windows::connections::State::Changed => {
                            "账号已变更或正在监控，请核对账号并先撤销活动授权"
                        }
                        agentmochi_windows::connections::State::Auth => {
                            "密钥无效，请使用不含空格的可见 ASCII 字符，最长 16 KiB"
                        }
                        _ => "无法保存本机凭据",
                    },
                )?;
                println!("已加密保存");
            }
        }
        ["balance", rest @ ..] => {
            let (id, account_scope) = match rest {
                [id] => (*id, false),
                [id, "--account"] => (*id, true),
                _ => return Err("用法：agentmochi balance <账号 ID> [--account]".into()),
            };
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let transport = HttpTransport::new().map_err(|_| "无法初始化 HTTPS 客户端")?;
            let output = run_balance(
                &root,
                &store,
                id,
                account_scope,
                &transport,
                &confirm_balance,
            )?;
            println!("{}", output.to_json()?);
        }
        ["claude-bridge", id] => {
            if let Ok(id) = id.parse::<u64>() {
                let mut stdin = io::stdin().lock();
                let _ = bridge_sample(&root, &store, id, &mut stdin, now_unix());
            }
        }
        ["quota", rest @ ..] => {
            let (id, codex_exe) = match rest {
                [id] => (*id, None),
                [id, "--codex-exe", path] => (*id, Some(*path)),
                _ => {
                    return Err(
                        "用法：agentmochi quota <账号 ID> [--codex-exe <绝对 codex.exe 路径>]"
                            .into(),
                    );
                }
            };
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let config = store.load()?;
            let account = config
                .accounts
                .iter()
                .find(|account| account.id == id)
                .ok_or("找不到该账号")?;
            if !account.enabled {
                return Err(QuotaError::Disabled.into());
            }
            if runtime_bound(&root, account) {
                return Err(BOUND_RUNTIME_HINT.into());
            }
            let output = match account.provider {
                Provider::ClaudeCode => {
                    if codex_exe.is_some() {
                        return Err(QuotaError::CodexExeNotAllowed.into());
                    }
                    read_claude_quota(&root, &store, id, now_unix())?
                }
                Provider::Codex => {
                    let Some(path) = codex_exe else {
                        return Err(QuotaError::CodexExeRequired.into());
                    };
                    let factory = StdCodexFactory;
                    run_codex_quota(&store, id, path, &factory, &confirm_codex, &now_unix)?
                }
                Provider::GithubCopilot => {
                    return Err("GitHub Copilot 请在设置 → 连接与授权中开启自动监控，或运行 agentmochi refresh <账号 ID> --copilot-runtime <绝对 copilot-runtime.exe 路径> 进行单次查询".into());
                }
                _ => return Err(QuotaError::UnsupportedProvider.into()),
            };
            println!("{}", output.to_json()?);
        }
        ["refresh", rest @ ..] => {
            let args = parse_refresh_args(rest)?;
            let transport = HttpTransport::new().map_err(|_| "无法初始化 HTTPS 客户端")?;
            let outcome = run_refresh_ext(
                &root,
                &store,
                args.target,
                args.codex_exe,
                args.copilot_runtime,
                &transport,
                &confirm_balance,
                &confirm_codex,
                &confirm_copilot,
                &StdCodexFactory,
                &SdkCopilotRuntime,
                &now_unix,
            )?;
            println!("{}", outcome.report.to_json()?);
            return Ok(ExitCode::from(outcome.exit.code()));
        }
        ["status", "--json"] => {
            let report = run_status(&root, &store, &now_unix)?;
            println!("{}", report.to_json()?);
        }
        ["status", ..] => {
            return Err("用法：agentmochi status --json".into());
        }
        ["monitor", "enable", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let message = monitor::enable(&root, &store, id, &confirm_monitor, &now_unix)?;
            println!("{message}");
        }
        ["monitor", "disable", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let message = monitor::disable(&root, &store, id)?;
            println!("{message}");
        }
        ["monitor", "list"] => {
            let text = monitor::list(&root, &store, &now_unix)?;
            println!("{text}");
        }
        ["monitor", ..] => {
            return Err(
                "用法：agentmochi monitor enable <账号 ID> | disable <账号 ID> | list".into(),
            );
        }
        ["summary", rest @ ..] => {
            let message = summary::run_command(&root, rest)?;
            println!("{message}");
        }
        ["skin", "apply", key, file] => {
            skin::install(
                &root,
                accounts::parse_account_provider(key)?,
                Path::new(file),
            )?;
            println!("皮肤已应用，下次预警生效。");
        }
        ["skin", "reset", key] => {
            skin::reset(&root, accounts::parse_account_provider(key)?)?;
            println!("已恢复默认皮肤。");
        }
        ["settings", rest @ ..] => {
            let message = settings_cli::run_command(&root, rest, now_unix())?;
            println!("{message}");
        }
        ["account", "add", provider, alias, rest @ ..] => {
            let enabled = match rest {
                [] => false,
                ["--enabled"] => true,
                _ => return Err("用法：agentmochi account add <服务> <标签> [--enabled]".into()),
            };
            let provider = accounts::parse_account_provider(provider)?;
            let account = accounts::add(&root, &store, provider, alias, enabled)?;
            println!(
                "已添加账号 #{}（{}，{}，{}）",
                account.id,
                cache::provider_segment(account.provider),
                account.alias,
                if account.enabled {
                    "已启用"
                } else {
                    "已禁用"
                }
            );
        }
        ["account", "list"] => {
            println!("{}", accounts::list_text(&store, &root)?);
        }
        ["account", "rename", id, alias] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let account = accounts::rename(&store, id, alias)?;
            println!("账号 #{} 已重命名为 {}", account.id, account.alias);
        }
        ["account", "enable", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            println!("{}", accounts::set_enabled(&root, &store, id, true)?);
        }
        ["account", "disable", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            println!("{}", accounts::set_enabled(&root, &store, id, false)?);
        }
        ["account", "default", provider, id] => {
            let provider = accounts::parse_account_provider(provider)?;
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            println!("{}", accounts::set_default(&root, &store, provider, id)?);
        }
        ["account", "delete", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let report = accounts::delete(&root, &store, id, &confirm_account_delete, now_unix())?;
            println!(
                "已删除账号 #{}（{}）：清理 {} 条历史与诊断，凭据{}，后台授权{}，默认摘要绑定{}",
                report.account_id,
                cache::provider_segment(report.provider),
                report.history_deleted,
                if report.credential_removed {
                    "已删除"
                } else {
                    "原本不存在"
                },
                if report.monitor_revoked {
                    "已撤销"
                } else {
                    "原本未启用"
                },
                if report.default_view_cleared {
                    "已清除"
                } else {
                    "未设置"
                }
            );
        }
        ["account", ..] => {
            return Err(
                "用法：agentmochi account add|list|rename|enable|disable|default|delete".into(),
            );
        }
        ["history", "clear", id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let deleted = accounts::clear_history(&root, &store, id, &confirm_clear_history)?;
            println!("已清空账号 #{id} 的 {deleted} 条历史与诊断记录");
        }
        ["history", id, "--json"] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let config = load_config(&store)?.ok_or("找不到该账号")?;
            let account = config
                .accounts
                .iter()
                .find(|account| account.id == id)
                .ok_or("找不到该账号")?;
            let report = records::query_history(
                &root,
                account.provider,
                id,
                records::DEFAULT_HISTORY_LIMIT,
                now_unix(),
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|_| "无法生成输出")?
            );
        }
        ["history", ..] => return Err("用法：agentmochi history <账号 ID> --json".into()),
        ["diagnostics", "--json"] => {
            let accounts: Vec<(Provider, u64)> = match load_config(&store)? {
                Some(config) => config
                    .accounts
                    .iter()
                    .map(|account| (account.provider, account.id))
                    .collect(),
                None => {
                    eprintln!("{EMPTY_HINT}");
                    Vec::new()
                }
            };
            let report = records::query_diagnostics(
                &root,
                &accounts,
                records::DEFAULT_DIAGNOSTIC_LIMIT,
                now_unix(),
            )?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|_| "无法生成输出")?
            );
        }
        ["diagnostics", ..] => return Err("用法：agentmochi diagnostics --json".into()),
        _ => return Err(USAGE.into()),
    }
    Ok(ExitCode::SUCCESS)
}

struct RefreshArgs<'a> {
    target: Option<u64>,
    codex_exe: Option<&'a str>,
    copilot_runtime: Option<&'a str>,
}

fn parse_refresh_args<'a>(args: &[&'a str]) -> Result<RefreshArgs<'a>, Box<dyn Error>> {
    const USAGE: &str = "用法：agentmochi refresh [<账号 ID>] [--codex-exe <绝对 codex.exe 路径> | --copilot-runtime <绝对 copilot-runtime.exe 路径>]";
    let mut target = None;
    let mut codex_exe = None;
    let mut copilot_runtime = None;
    let mut index = 0;
    while index < args.len() {
        match args[index] {
            "--codex-exe" => {
                if codex_exe.is_some() || copilot_runtime.is_some() {
                    return Err(USAGE.into());
                }
                let Some(path) = args.get(index + 1) else {
                    return Err(USAGE.into());
                };
                codex_exe = Some(*path);
                index += 2;
            }
            "--copilot-runtime" => {
                if copilot_runtime.is_some() || codex_exe.is_some() {
                    return Err(USAGE.into());
                }
                let Some(path) = args.get(index + 1) else {
                    return Err(USAGE.into());
                };
                copilot_runtime = Some(*path);
                index += 2;
            }
            value if value.starts_with('-') => return Err(USAGE.into()),
            value => {
                if target.is_some() {
                    return Err(USAGE.into());
                }
                target = Some(value.parse::<u64>().map_err(|_| "账号 ID 无效")?);
                index += 1;
            }
        }
    }
    Ok(RefreshArgs {
        target,
        codex_exe,
        copilot_runtime,
    })
}

fn confirm_credential(account: &Account, write: bool) -> bool {
    let verb = if write {
        "保存或覆盖"
    } else {
        "读取并验证"
    };
    eprint!(
        "允许{} {:?} 账号 #{} ({}) 的本机 DPAPI 凭据？[y/N] ",
        verb, account.provider, account.id, account.alias
    );
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_balance(account: &Account) -> bool {
    eprint!(
        "允许使用账号 #{} ({}) 的本机 DPAPI 凭据发起上述查询？[y/N] ",
        account.id, account.alias
    );
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_codex(account: &Account, exe: &Path) -> bool {
    eprintln!("{}", codex_notice(account, exe));
    eprint!("确认以上别名与路径对应当前 Codex 登录？[y/N] ");
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_copilot(account: &Account, runtime: &Path) -> bool {
    eprintln!("{}", copilot_notice(account, runtime));
    eprint!("确认以上别名、当前 GitHub Copilot 登录和 runtime 路径？[y/N] ");
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_monitor(account: &Account, notice: &str) -> bool {
    eprintln!("{notice}");
    eprint!("确认授权账号 #{} 的后台监控？[y/N] ", account.id);
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_account_delete(account: &Account, prompt: &str) -> bool {
    eprintln!("{prompt}");
    eprint!("确认删除账号 #{}（{}）？[y/N] ", account.id, account.alias);
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}

fn confirm_clear_history(account: &Account, prompt: &str) -> bool {
    eprintln!("{prompt}");
    eprint!("确认清空账号 #{} 的历史？[y/N] ", account.id);
    let mut answer = String::new();
    io::stderr().flush().is_ok()
        && io::stdin().is_terminal()
        && io::stdin().read_line(&mut answer).is_ok()
        && answer.trim().eq_ignore_ascii_case("y")
}
