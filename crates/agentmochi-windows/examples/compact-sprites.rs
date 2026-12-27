//! Build selected, losslessly verified sprite packs in a new directory.
//! Usage: compact-sprites <source> <new-directory> deepseek [codex ...]
use agentmochi_windows::hd::{Reader, TOTAL, Writer};
use std::{
    env,
    fs::{self, File},
    io::{self, Read, Seek},
    path::{Component, Path, PathBuf},
    time::Instant,
};

const NAMES: [&str; 8] = [
    "deepseek",
    "codex",
    "claude_code",
    "kimi",
    "grok",
    "gemini",
    "doubao",
    "qwen",
];

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason)
}

fn local_path(path: &Path) -> io::Result<PathBuf> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(invalid("Parent traversal is not allowed"));
    }
    let path = std::path::absolute(path)?;
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(invalid("Use a local disk path"));
    }
    Ok(path)
}

fn check_directory(path: &Path) -> io::Result<()> {
    let mut current = PathBuf::new();
    for part in path.components() {
        current.push(part);
        if matches!(part, Component::Normal(_)) && !regular_metadata(&current)?.is_dir() {
            return Err(invalid("Expected a directory"));
        }
    }
    Ok(())
}

fn regular_metadata(path: &Path) -> io::Result<fs::Metadata> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return Err(invalid("Reparse points are not allowed"));
    }
    if meta.is_symlink() {
        return Err(invalid("Symlinks are not allowed"));
    }
    Ok(meta)
}

fn convert(source: &Path, stage: &Path, name: &str) -> io::Result<()> {
    let filename = format!("{name}.pack");
    let input = source.join(&filename);
    let output = stage.join(&filename);
    if !regular_metadata(&input)?.is_file() {
        return Err(invalid("Expected a regular file"));
    }
    let mut file = File::open(input)?;
    let before = file.metadata()?.len();
    let mut original = Reader::open(file.try_clone()?)?;
    let mut dest = File::create_new(&output)?;
    if original.version() == 3 {
        // The cloned handle shares the seek position. Copy the full file.
        file.rewind()?;
        if io::copy(&mut file.take(before), &mut dest)? != before {
            return Err(invalid("Truncated source file"));
        }
    } else {
        let mut writer = Writer::new(&mut dest)?;
        for index in 0..TOTAL {
            writer.push(&original.frame(index)?)?;
        }
        writer.finish()?;
    }
    dest.sync_all()?;
    let after = dest.metadata()?.len();
    drop(dest);

    // Reopen using the playback decoder. Only a pair of decoded frames is
    // retained for comparison. Exclude source reads from output timings.
    let mut times = [0u128; TOTAL];
    let mut result = Reader::open(File::open(output)?)?;
    if result.version() != 3 {
        return Err(invalid("Expected AMHD v3"));
    }
    for (index, time) in times.iter_mut().enumerate() {
        let expected = original.frame(index)?;
        let start = Instant::now();
        let pixels = result.frame(index)?;
        *time = start.elapsed().as_micros();
        if pixels != expected {
            return Err(io::Error::other(format!("Pixels differ at frame {index}")));
        }
    }
    let first = times[0];
    times.sort_unstable();
    println!(
        "{name} v{}->v3 input_bytes={before} output_bytes={after} frames={TOTAL} first_us={first} mean_us={} p95_us={} max_us={}",
        original.version(),
        times.iter().sum::<u128>() / TOTAL as u128,
        times[(TOTAL * 95).div_ceil(100) - 1],
        times[TOTAL - 1],
    );
    Ok(())
}

fn build(source: &Path, output: &Path, names: &[&str]) -> io::Result<()> {
    if names.is_empty()
        || names
            .iter()
            .enumerate()
            .any(|(i, name)| !NAMES.contains(name) || names[..i].contains(name))
    {
        return Err(invalid(
            "Specify one or more distinct supported sprite names",
        ));
    }
    let source = local_path(source)?;
    let output = local_path(output)?;
    let parent = output
        .parent()
        .ok_or_else(|| invalid("Invalid output directory"))?;
    check_directory(&source)?;
    check_directory(parent)?;
    match output.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
        Ok(_) => return Err(invalid("Output already exists")),
    }
    let stage = tempfile::tempdir_in(parent)?;
    for name in names {
        convert(&source, stage.path(), name)
            .map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))?;
    }
    fs::rename(stage.path(), output)?;
    let _ = stage.keep();
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [source, output, names @ ..] = args.as_slice() else {
        return Err(invalid(
            "Usage: compact-sprites <source> <new-directory> <sprite> ...",
        ));
    };
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    build(source.as_ref(), output.as_ref(), &names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_untrusted_selection_and_never_publishes_invalid_data() {
        let source = tempfile::tempdir().unwrap();
        let dst = source.path().join("result");
        let pack = source.path().join("kimi.pack");
        fs::write(&pack, b"invalid").unwrap();
        for names in [&[][..], &["../kimi"], &["kimi", "kimi"], &["kimi"]] {
            assert!(build(source.path(), &dst, names).is_err());
            assert!(!dst.exists());
        }
        assert!(build(source.path(), source.path(), &["kimi"]).is_err());
        assert_eq!(fs::read(pack).unwrap(), b"invalid");
    }
}
