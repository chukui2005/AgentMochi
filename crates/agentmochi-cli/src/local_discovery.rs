//! Bounded local suggestions for Settings. Discovery never launches a binary,
//! reads a profile or replaces a path the user authorized.
use super::{Path, PathBuf, Provider, env};
use crate::local_program;

const AGENTS: [(Provider, &str); 3] = [
    (Provider::Codex, "codex.exe"),
    (Provider::ClaudeCode, "claude.exe"),
    (Provider::GithubCopilot, "copilot-runtime.exe"),
];

pub(super) fn inspect() -> Vec<(Provider, String)> {
    let local = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let programs = env::var_os("ProgramFiles").map(PathBuf::from);
    let desktop = desktop_dirs(
        crate::codex_package::registered().ok(),
        local.as_deref(),
        programs.as_deref(),
    );
    let prefixes = [
        env::var_os("npm_config_prefix").map(PathBuf::from),
        env::var_os("APPDATA").map(|p| PathBuf::from(p).join("npm")),
        programs.map(|p| p.join("nodejs")),
    ];
    discover(
        env::split_paths(&env::var_os("PATH").unwrap_or_default()),
        desktop.into_iter(),
        prefixes.into_iter().flatten().flat_map(npm_dirs),
    )
}

fn desktop_dirs(
    package: Option<PathBuf>,
    local: Option<&Path>,
    programs: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<_> = package
        .as_deref()
        .into_iter()
        .map(crate::codex_package::resources)
        .collect();
    if let Some(root) = local {
        dirs.push(root.join("Programs").join("Codex").join("resources"));
        dirs.push(root.join("Programs").join("OpenAI Codex").join("resources"));
        dirs.push(root.join("OpenAI").join("Codex").join("resources"));
    }
    if let Some(root) = programs {
        dirs.push(root.join("Codex").join("resources"));
        dirs.push(root.join("OpenAI Codex").join("resources"));
    }
    dirs
}

// npm may hoist the platform package or nest it in @openai/codex. Older
// installations bundled vendor directly and used codex/ instead of bin/.
#[cfg(target_arch = "aarch64")]
const PLATFORM: (&str, &str) = ("codex-win32-arm64", "aarch64-pc-windows-msvc");
#[cfg(not(target_arch = "aarch64"))]
const PLATFORM: (&str, &str) = ("codex-win32-x64", "x86_64-pc-windows-msvc");

fn npm_dirs(prefix: PathBuf) -> impl Iterator<Item = PathBuf> {
    let packages = prefix.join("node_modules").join("@openai");
    let cli = packages.join("codex");
    [
        packages.join(PLATFORM.0),
        cli.join("node_modules").join("@openai").join(PLATFORM.0),
        cli,
    ]
    .into_iter()
    .flat_map(|package| {
        let vendor = package.join("vendor").join(PLATFORM.1);
        [vendor.join("bin"), vendor.join("codex")]
    })
}

fn searchable(dir: &Path) -> bool {
    dir.components().count() <= 64 && local_program::directory(dir).is_ok()
}

fn codex_launcher(dir: &Path) -> bool {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    name.eq_ignore_ascii_case("WindowsApps")
        || (name.eq_ignore_ascii_case("app")
            && dir
                .parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().starts_with("openai.codex_")))
}

fn candidate(dir: &Path, file_name: &str) -> Option<String> {
    if file_name == "codex.exe" && codex_launcher(dir) {
        return None;
    }
    let file = dir.join(file_name);
    if local_program::regular_file(&file).ok()?.len() == 0 {
        return None;
    }
    file.to_str().map(str::to_owned)
}

pub(super) fn discover(
    paths: impl Iterator<Item = PathBuf>,
    desktop: impl Iterator<Item = PathBuf>,
    npm: impl Iterator<Item = PathBuf>,
) -> Vec<(Provider, String)> {
    let mut found = Vec::new();
    let codex = |dir: PathBuf| {
        searchable(&dir)
            .then(|| candidate(&dir, "codex.exe"))
            .flatten()
    };
    if let Some(raw) = desktop.take(24).find_map(codex) {
        found.push((Provider::Codex, raw));
    }
    for dir in paths.take(192).filter(|p| searchable(p)) {
        for (provider, name) in AGENTS {
            if found.iter().any(|(p, _)| *p == provider) {
                continue;
            }
            if let Some(raw) = candidate(&dir, name) {
                found.push((provider, raw));
            }
        }
        if found.len() == AGENTS.len() {
            break;
        }
    }
    if !found.iter().any(|(p, _)| *p == Provider::Codex)
        && let Some(raw) = npm.take(18).find_map(codex)
    {
        found.push((Provider::Codex, raw));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, iter::empty};

    fn fixture(dir: &Path) -> (Provider, String) {
        fs::create_dir_all(dir).unwrap();
        let exe = dir.join("codex.exe");
        fs::write(&exe, b"inert fixture").unwrap();
        (Provider::Codex, exe.to_str().unwrap().to_owned())
    }

    #[test]
    fn registered_resources_win_over_path_and_app_aliases() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("测试 目录").join("WindowsApps");
        let package = root.join("OpenAI.Codex_99.7.1.2_x64__example");
        let app = package.join("app");
        fixture(&root);
        fixture(&app);
        assert!(discover([root, app.clone()].into_iter(), empty(), empty()).is_empty());
        let expected = fixture(&app.join("resources"));
        fixture(tmp.path());
        let desktop = desktop_dirs(Some(package), None, None);
        assert_eq!(
            discover(
                std::iter::once(tmp.path().to_owned()),
                desktop.into_iter(),
                empty()
            ),
            [expected]
        );
    }

    #[test]
    fn npm_candidates_support_current_and_legacy_layouts() {
        let tmp = tempfile::tempdir().unwrap();
        for (index, (relative, leaf)) in [
            (PLATFORM.0.to_owned(), "bin"),
            (
                format!("codex/node_modules/@openai/{}", PLATFORM.0),
                "codex",
            ),
            ("codex".into(), "codex"),
        ]
        .into_iter()
        .enumerate()
        {
            let prefix = tmp.path().join(index.to_string());
            let dir = prefix
                .join("node_modules/@openai")
                .join(relative)
                .join("vendor")
                .join(PLATFORM.1)
                .join(leaf);
            fixture(&dir);
            let result = discover(empty(), empty(), npm_dirs(prefix));
            assert_eq!(result.len(), 1);
            assert_eq!(Path::new(&result[0].1), dir.join("codex.exe"));
        }
    }

    #[test]
    fn reject_stubs_and_invalid_paths_and_bound_search() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_owned();
        fs::write(dir.join("codex.exe"), []).unwrap();
        assert!(discover(std::iter::once(dir.clone()), empty(), empty()).is_empty());
        fixture(&dir);
        assert!(!searchable(&dir.join("a/..")));
        assert!(!searchable(Path::new(r"\\server\share")));
        let paths = std::iter::repeat_n(PathBuf::from("."), 192).chain(std::iter::once(dir));
        assert!(discover(paths, empty(), empty()).is_empty());
    }
}
