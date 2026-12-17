use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--version" => println!("AgentMochi {}", env!("CARGO_PKG_VERSION")),
        [] => println!("AgentMochi • Windows\nUsage: agentmochi --version"),
        _ => {
            eprintln!("Usage: agentmochi --version");
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
