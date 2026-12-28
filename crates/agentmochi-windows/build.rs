fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    // Library unit tests run in a separate executable from the CLI.
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/agentmochi.manifest");
    println!("cargo::rerun-if-changed={manifest}");
    println!("cargo::rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo::rustc-link-arg=/MANIFESTINPUT:{manifest}");
}
