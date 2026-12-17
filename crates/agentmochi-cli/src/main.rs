use agentmochi_adapters::HttpTransport;
use agentmochi_cli::balance::run_balance;
use agentmochi_core::{config::ConfigStore, credentials::AuthorizedCredential, model::Account};
use std::{
    env,
    error::Error,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

const USAGE: &str = "AgentMochi • Windows
  agentmochi --version
  agentmochi config init | check | restore
  agentmochi config interval <seconds>
  agentmochi credential set <account-id>
  agentmochi credential check <account-id>
  agentmochi balance <account-id> [--account]
balance 仅在该账号启用并经确认后解密本机凭据，向固定官方地址发起一次 HTTPS 请求。
OpenRouter 默认只查 Key 限额，加 --account 才查账户额度，两者互不替代；
其他服务只有账户余额，不接受 --account。
密钥仅在确认后通过终端输入。check 仅验证本机解密，不联网。";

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
