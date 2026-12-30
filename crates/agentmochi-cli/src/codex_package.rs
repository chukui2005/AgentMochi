//! Only a registered Microsoft Store update can move an existing Codex grant.
//! Neither the executable search path nor a similarly named folder is a grant.
use crate::local_program::{self, VerificationError};
use std::path::{Path, PathBuf};

const CODEX_FAMILY: &str = "OpenAI.Codex_2p2nqsd0c76g0";

#[cfg(windows)]
impl From<windows::core::Error> for VerificationError {
    fn from(_: windows::core::Error) -> Self {
        Self::Unavailable
    }
}

#[cfg(windows)]
pub(crate) fn registered() -> Result<PathBuf, VerificationError> {
    use windows::{
        ApplicationModel::PackageSignatureKind,
        Management::Deployment::{PackageManager, PackageTypes},
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        core::HSTRING,
    };

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: balance this worker's successful RoInitialize after COM objects drop.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: called on the blocking discovery/monitor worker, never the UI thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _apartment = Apartment;
    let family = HSTRING::from(CODEX_FAMILY);
    // An empty SID restricts the query to the current user. Exclude resource
    // and framework packages. Never choose the first of multiple main packages.
    let packages = PackageManager::new()?
        .FindPackagesByUserSecurityIdPackageFamilyNameWithPackageTypes(
            &HSTRING::new(),
            &family,
            PackageTypes::Main,
        )?;
    let items = packages.First()?;
    if !items.HasCurrent()? {
        return Err(VerificationError::Unavailable);
    }
    let package = items.Current()?;
    let id = package.Id()?;
    if items.MoveNext()?
        || id.FamilyName()? != family
        || package.SignatureKind()? != PackageSignatureKind::Store
        || package.IsDevelopmentMode()?
    {
        return Err(VerificationError::Untrusted);
    }
    let status = package.Status()?;
    if status.Tampered()? {
        return Err(VerificationError::Untrusted);
    }
    if !status.VerifyIsOK()? || status.DeploymentInProgress()? || status.Servicing()? {
        return Err(VerificationError::Unavailable);
    }
    let root = PathBuf::from(package.InstalledPath()?.to_os_string());
    if root.file_name() != Some(id.FullName()?.to_os_string().as_os_str()) {
        return Err(VerificationError::Untrusted);
    }
    Ok(root)
}

#[cfg(not(windows))]
pub(crate) fn registered() -> Result<PathBuf, VerificationError> {
    Err(VerificationError::Untrusted)
}

// The old package may already have been uninstalled. Compare its protected
// path to the OS result, never reconstruct a new install path from a glob.
struct Install<'a> {
    directory: &'a str,
    architecture: &'a str,
    version: [u16; 4],
}

impl<'a> Install<'a> {
    fn parse(root: &'a Path) -> Option<Self> {
        let directory = root.parent()?;
        if !directory
            .file_name()?
            .to_str()?
            .eq_ignore_ascii_case("WindowsApps")
        {
            return None;
        }
        let name = root.file_name()?.to_str()?;
        let (name, rest) = name.split_once('_')?;
        let (version, platform) = rest.split_once('_')?;
        let (architecture, publisher) = platform.split_once("__")?;
        let architecture = ["x64", "arm64", "x86"]
            .into_iter()
            .find(|value| value.eq_ignore_ascii_case(architecture))?;
        let (expected_name, expected_publisher) = CODEX_FAMILY.split_once('_')?;
        if !name.eq_ignore_ascii_case(expected_name)
            || !publisher.eq_ignore_ascii_case(expected_publisher)
        {
            return None;
        }
        let mut parts = version.split('.');
        let mut version = [0; 4];
        for field in &mut version {
            let part = parts.next()?;
            if part.starts_with('+') || (part.len() > 1 && part.starts_with('0')) {
                return None;
            }
            *field = part.parse().ok()?;
        }
        parts.next().is_none().then_some(Self {
            directory: directory.to_str()?,
            architecture,
            version,
        })
    }
}

pub(crate) fn resources(root: &Path) -> PathBuf {
    root.join("app").join("resources")
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct StoreProgram {
    pub path: PathBuf,
    pub upgraded: bool,
}

fn installation(approved: &Path) -> Option<Install<'_>> {
    let root = approved.ancestors().nth(3)?;
    let install = Install::parse(root)?;
    resources(root)
        .join("codex.exe")
        .as_os_str()
        .eq_ignore_ascii_case(approved.as_os_str())
        .then_some(install)
}

pub(crate) fn is_store_layout(resolved: &str) -> bool {
    installation(Path::new(resolved)).is_some()
}

/// Only a strictly newer, verified Store version may change the pinned digest.
pub(crate) fn resolve(
    approved: &Path,
    lookup: impl FnOnce() -> Result<PathBuf, VerificationError>,
) -> Result<Option<StoreProgram>, VerificationError> {
    // A path entered by hand can use forward slashes even after enrollment.
    #[cfg(windows)]
    let native = approved
        .to_str()
        .filter(|s| s.contains('/'))
        .map(|s| s.replace('/', "\\"));
    #[cfg(windows)]
    let approved = native.as_deref().map(Path::new).unwrap_or(approved);
    let Some(old) = installation(approved) else {
        return Ok(None);
    };
    let current = lookup()?;
    let new = Install::parse(&current).ok_or(VerificationError::Untrusted)?;
    if !old.directory.eq_ignore_ascii_case(new.directory)
        || old.architecture != new.architecture
        || old.version > new.version
    {
        return Err(VerificationError::Untrusted);
    }
    let dir = resources(&current);
    local_program::directory(&dir)?;
    let path = dir.join("codex.exe");
    local_program::regular_file(&path)?;
    Ok(Some(StoreProgram {
        path,
        upgraded: new.version > old.version,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_grant_rejects_other_installations_and_non_upgrades() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("WindowsApps");
        let previous = dir.join("OpenAI.Codex_2.10.0.0_x64__2p2nqsd0c76g0");
        let approved = resources(&previous).join("codex.exe");
        for candidate in [
            dir.join("OpenAI.Codex_2.9.0.0_x64__2p2nqsd0c76g0"),
            dir.join("OpenAI.Codex_2.11.0.0_arm64__2p2nqsd0c76g0"),
            dir.join("OpenAI.Codex_2.11.0.0_x64__other"),
            dir.join("OpenAI.Codex_2.11.0.0_x64_en-us_2p2nqsd0c76g0"),
            dir.join("OpenAI.Codex_2.11.0.0.1_x64__2p2nqsd0c76g0"),
            dir.join("OpenAI.Codex_2.65536.0.0_x64__2p2nqsd0c76g0"),
            dir.join("Other.Codex_2.11.0.0_x64__2p2nqsd0c76g0"),
            dir.join("other/WindowsApps/OpenAI.Codex_3.0.0.0_x64__2p2nqsd0c76g0"),
        ] {
            assert_eq!(
                resolve(&approved, || Ok(candidate)),
                Err(VerificationError::Untrusted)
            );
        }
        for other in [
            previous.join("app/Codex.exe"),
            previous.join("other/resources/codex.exe"),
            temp.path().join("npm/codex.exe"),
        ] {
            assert_eq!(resolve(&other, || unreachable!()), Ok(None));
        }
        let update = dir.join("OpenAI.Codex_2.11.0.0_x64__2p2nqsd0c76g0");
        assert_eq!(
            resolve(&approved, || Ok(update.clone())),
            Err(VerificationError::Unavailable)
        );
        let exe = resources(&update).join("codex.exe");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"new").unwrap();
        let expected = Ok(Some(StoreProgram {
            path: exe.clone(),
            upgraded: true,
        }));
        assert_eq!(resolve(&approved, || Ok(update.clone())), expected);
        #[cfg(windows)]
        {
            let typed = approved
                .to_str()
                .unwrap()
                .to_ascii_uppercase()
                .replace('\\', "/");
            assert_eq!(resolve(Path::new(&typed), || Ok(update.clone())), expected);
        }
        assert_eq!(
            resolve(&exe, || Ok(update)),
            Ok(Some(StoreProgram {
                path: exe,
                upgraded: false
            }))
        );
    }
}

#[cfg(all(windows, test))]
#[test]
#[ignore = "requires an installed Store copy of Codex, reads metadata only"]
fn registered_store_codex_has_a_native_runtime() {
    let root = registered().unwrap();
    let installed = resources(&root).join("codex.exe");
    let same = resolve(&installed, registered).unwrap().unwrap();
    assert_eq!(same.path, installed);
    assert!(!same.upgraded);
    let previous = root
        .parent()
        .unwrap()
        .join("OpenAI.Codex_0.1.0.0_x64__2p2nqsd0c76g0");
    let old = resources(&previous).join("codex.exe");
    assert_eq!(
        resolve(&old, registered),
        Ok(Some(StoreProgram {
            path: installed,
            upgraded: true
        }))
    );
}
