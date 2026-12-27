#[cfg(windows)]
mod win_resource;
fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    #[cfg(windows)]
    win_resource::embed();
    let manifest = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../agentmochi-windows/agentmochi.manifest"
    );
    println!("cargo::rerun-if-changed={manifest}");
    println!("cargo::rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo::rustc-link-arg-bins=/MANIFESTINPUT:{manifest}");
}
