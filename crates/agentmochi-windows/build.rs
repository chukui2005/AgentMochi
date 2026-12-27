fn main() {
    // A clean public checkout may omit separately licensed local artwork.
    println!("cargo:rustc-check-cfg=cfg(local_provider_masks)");
    println!("cargo:rerun-if-changed=src/marks");
    let marks = [
        "deepseek",
        "claude",
        "codex",
        "kimi",
        "githubcopilot",
        "cursor",
        "zhipu",
        "siliconcloud",
        "openrouter",
    ];
    if std::env::var_os("CARGO_FEATURE_TEXT_MARKS").is_none()
        && marks.iter().all(|m| {
            std::fs::metadata(format!("src/marks/{m}.alpha")).is_ok_and(|f| f.len() == 96 * 96)
        })
    {
        println!("cargo:rustc-cfg=local_provider_masks");
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    // Library unit tests run in a separate executable from the CLI.
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/agentmochi.manifest");
    println!("cargo::rerun-if-changed={manifest}");
    println!("cargo::rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo::rustc-link-arg=/MANIFESTINPUT:{manifest}");
}
