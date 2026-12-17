use agentmochi_adapters::HttpTransport;
use agentmochi_cli::balance::run_balance;
use agentmochi_cli::{
    claude::{bridge_sample, read_claude_quota},
    codex::{StdCodexFactory, codex_notice, run_codex_quota},
    quota::{QuotaError, now_unix},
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
  agentmochi --version
  agentmochi config init | check | restore
  agentmochi config interval <seconds>
  agentmochi credential set <account-id>
  agentmochi credential check <account-id>
  agentmochi balance <account-id> [--account]
  agentmochi claude-bridge <account-id>
  agentmochi quota <account-id> [--codex-exe <绝对 codex.exe 路径>]
balance 仅在该账号启用并经确认后解密本机凭据，向固定官方地址发起一次 HTTPS 请求。
OpenRouter 默认只查 Key 限额，加 --account 才查账户额度，两者互不替代；
其他服务只有账户余额，不接受 --account。
密钥仅在确认后通过终端输入。check 仅验证本机解密，不联网。
claude-bridge 由用户手动加入 Claude Code statusLine，从 stdin 读取有界 JSON，
只保存白名单额度字段且不输出内容；quota 对 Claude 只重读最近样本，对 Codex
仅在交互终端确认当前登录对应别名和绝对 codex.exe 路径后启动一次 app-server，
不保存路径、不读取凭据或日志、不猜测账号身份。其他服务暂不支持额度查询。";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let args: Vec<_> = args.iter().map(|a| a.to_str().unwrap_or("")).collect();
    match args.as_slice() {
        [] | ["--help"] | ["-h"] => {
            println!("{USAGE}");
            return Ok(());
        }
        ["--version"] => {
            println!("AgentMochi {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    let base = env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("APPDATA 路径无效")?;
    let root = base.join("AgentMochi");
    let store = ConfigStore::new(&root);
    match args.as_slice() {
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
        ["credential", action @ ("set" | "check"), id] => {
            let id = id.parse::<u64>().map_err(|_| "账号 ID 无效")?;
            let config = store.load()?;
            let account = config
                .accounts
                .iter()
                .find(|a| a.id == id)
                .ok_or("找不到该账号")?;
            let write = *action == "set";
            let verb = if write {
                "保存或覆盖"
            } else {
                "读取并验证"
            };
            let cred = AuthorizedCredential::request(&root, account, |a| {
                eprint!(
                    "允许{} {:?} 账号 #{} ({}) 的本机 DPAPI 凭据？[y/N] ",
                    verb, a.provider, a.id, a.alias
                );
                let mut answer = String::new();
                io::stderr().flush().is_ok()
                    && io::stdin().is_terminal()
                    && io::stdin().read_line(&mut answer).is_ok()
                    && answer.trim().eq_ignore_ascii_case("y")
            })?;
            if write {
                cred.save(|| rpassword::prompt_password("输入 API Key（隐藏输入）："))?;
                println!("已加密保存");
            } else {
                cred.with_secret(|_| ())?;
                println!("本地解密成功，未验证远端授权");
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
                _ => return Err(QuotaError::UnsupportedProvider.into()),
            };
            println!("{}", output.to_json()?);
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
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
