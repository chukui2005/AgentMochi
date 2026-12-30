//! RUSTC_WORKSPACE_WRAPPER keeps coverage out of third-party dependencies.
use std::{env, process::Command};

fn main() {
    let mut args = env::args_os().skip(1);
    let mut rustc = Command::new(args.next().expect("missing compiler"));
    let result = rustc
        .args(args)
        .arg("-Cinstrument-coverage")
        .status()
        .expect("cannot run rustc");
    std::process::exit(result.code().unwrap_or(1));
}
