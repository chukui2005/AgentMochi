//! 按服务绑定的 精灵资源加载与损坏回退。
//!
//! v0.0.12 临时占位素材仅用于测试，不作为默认
//! 精灵美术；状态、服务绑定与窗口渲染独立于资源，后续可直接替换为定稿素材。
//! `.mchi` 格式：`MCHI` + version/width/height/delay_ms/frame_count/reserved（u16 LE）
//! + 逐帧 64×64 预乘 Alpha BGRA。解码严格校验长度、尺寸与预乘范围，损坏时回退。

use agentmochi_core::{alerts::EventKind, model::Provider};

pub const MCHI_MAGIC: &[u8; 4] = b"MCHI";
pub const MCHI_VERSION: u16 = 1;
pub const MCHI_HEADER_BYTES: usize = 16;
pub const MAX_CHARACTER_DIMENSION: u16 = 256;
pub const MAX_CHARACTER_FRAMES: u16 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterState {
    #[cfg(test)]
    Idle,
    Sleepy,
    Wilted,
    Panic,
    Error,
    Recovered,
}

impl CharacterState {
    pub fn from_event(kind: EventKind) -> Self {
        match kind {
            EventKind::Sleepy => Self::Sleepy,
            EventKind::Wilted => Self::Wilted,
            EventKind::Panic => Self::Panic,
            EventKind::Error => Self::Error,
            EventKind::Recovered => Self::Recovered,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameSet {
    pub width: u16,
    pub height: u16,
    pub delay_ms: u16,
    /// 每帧为预乘 Alpha 的 BGRA 像素（宽 × 高 × 4）。
    pub frames: Vec<Vec<u8>>,
    /// 资源损坏时是否已回退到默认精灵。
    pub fallback: bool,
}

impl FrameSet {
    #[cfg(test)]
    pub fn duration_ms(&self) -> u64 {
        u64::from(self.delay_ms) * self.frames.len() as u64
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetError {
    TooShort,
    Magic,
    Version,
    Bounds,
    Length,
    Premultiplied,
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooShort => "精灵素材过短",
            Self::Magic => "精灵素材魔数无效",
            Self::Version => "精灵素材版本不受支持",
            Self::Bounds => "精灵素材尺寸或帧数超出范围",
            Self::Length => "精灵素材长度与头信息不符",
            Self::Premultiplied => "精灵素材预乘 Alpha 数据无效",
        })
    }
}

impl std::error::Error for AssetError {}

pub fn decode_asset(bytes: &[u8]) -> Result<FrameSet, AssetError> {
    if bytes.len() < MCHI_HEADER_BYTES {
        return Err(AssetError::TooShort);
    }
    if &bytes[0..4] != MCHI_MAGIC {
        return Err(AssetError::Magic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != MCHI_VERSION {
        return Err(AssetError::Version);
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]);
    let height = u16::from_le_bytes([bytes[8], bytes[9]]);
    let delay_ms = u16::from_le_bytes([bytes[10], bytes[11]]);
    let frame_count = u16::from_le_bytes([bytes[12], bytes[13]]);
    if width == 0
        || height == 0
        || width > MAX_CHARACTER_DIMENSION
        || height > MAX_CHARACTER_DIMENSION
        || frame_count == 0
        || frame_count > MAX_CHARACTER_FRAMES
        || !(16..=5_000).contains(&delay_ms)
    {
        return Err(AssetError::Bounds);
    }
    let frame_bytes = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(AssetError::Bounds)?;
    let total = usize::from(frame_count)
        .checked_mul(frame_bytes)
        .and_then(|data| data.checked_add(MCHI_HEADER_BYTES))
        .ok_or(AssetError::Bounds)?;
    if bytes.len() != total {
        return Err(AssetError::Length);
    }
    let mut frames = Vec::with_capacity(usize::from(frame_count));
    for index in 0..usize::from(frame_count) {
        let start = MCHI_HEADER_BYTES + index * frame_bytes;
        let frame = &bytes[start..start + frame_bytes];
        for pixel in frame.as_chunks::<4>().0 {
            let (b, g, r, a) = (pixel[0], pixel[1], pixel[2], pixel[3]);
            if b > a || g > a || r > a {
                return Err(AssetError::Premultiplied);
            }
        }
        frames.push(frame.to_vec());
    }
    Ok(FrameSet {
        width,
        height,
        delay_ms,
        frames,
        fallback: false,
    })
}

#[cfg(test)]
macro_rules! state_set {
    ($dir:literal) => {
        [
            include_bytes!(concat!($dir, "/idle.mchi")).as_slice(),
            include_bytes!(concat!($dir, "/sleepy.mchi")).as_slice(),
            include_bytes!(concat!($dir, "/wilted.mchi")).as_slice(),
            include_bytes!(concat!($dir, "/panic.mchi")).as_slice(),
            include_bytes!(concat!($dir, "/error.mchi")).as_slice(),
            include_bytes!(concat!($dir, "/recovered.mchi")).as_slice(),
        ]
    };
}

#[cfg(test)]
fn state_index(state: CharacterState) -> usize {
    match state {
        CharacterState::Idle => 0,
        CharacterState::Sleepy => 1,
        CharacterState::Wilted => 2,
        CharacterState::Panic => 3,
        CharacterState::Error => 4,
        CharacterState::Recovered => 5,
    }
}

#[cfg(test)]
fn provider_sets(provider: Provider) -> [&'static [u8]; 6] {
    match provider {
        Provider::ClaudeCode => state_set!("../assets/characters/claude_code"),
        Provider::Codex => state_set!("../assets/characters/codex"),
        Provider::Cursor => state_set!("../assets/characters/cursor"),
        Provider::GithubCopilot => state_set!("../assets/characters/github_copilot"),
        Provider::Deepseek => state_set!("../assets/characters/deepseek"),
        Provider::Kimi => state_set!("../assets/characters/kimi"),
        Provider::Glm => state_set!("../assets/characters/glm"),
        Provider::Siliconflow => state_set!("../assets/characters/siliconflow"),
        Provider::Openrouter => state_set!("../assets/characters/openrouter"),
    }
}

/// 按服务与状态加载内置精灵；损坏时先回退该服务的 `idle`，再回退程序化占位。
#[cfg(test)]
pub fn load_character(provider: Provider, state: CharacterState) -> FrameSet {
    let sets = provider_sets(provider);
    decode_or_fallback(provider, state, sets[state_index(state)])
}

/// Compiled by the CLI. Only read the requested state from the local cache.
fn installed(path: &std::path::Path, state: CharacterState) -> Option<FrameSet> {
    use std::io::{Read, Seek, SeekFrom};
    const LEN: usize = MCHI_HEADER_BYTES + 240 * 240 * 4 * 30;
    let index = match state {
        CharacterState::Sleepy => 0,
        CharacterState::Wilted => 1,
        CharacterState::Panic => 2,
        _ => return None,
    };
    use std::os::windows::fs::MetadataExt;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() != 3 * (LEN + 4) as u64 {
        return None;
    }
    file.seek(SeekFrom::Start(index * (LEN + 4) as u64)).ok()?;
    let mut checksum = [0; 4];
    file.read_exact(&mut checksum).ok()?;
    let mut data = vec![0; LEN];
    file.read_exact(&mut data).ok()?;
    if crc32fast::hash(&data) != u32::from_le_bytes(checksum) {
        return None;
    }
    let set = decode_asset(&data).ok()?;
    (set.width == 240 && set.height == 240 && set.frames.len() == 30).then_some(set)
}

fn custom_path(root: &std::path::Path, provider: Provider) -> std::path::PathBuf {
    root.join("skins").join(format!(
        "{}.pack",
        agentmochi_core::accounts::provider_key(provider)
    ))
}

/// Metadata only when opening settings. A catalog visit checks the imported
/// clips without starting a playback thread or touching the source images.
pub fn has_custom_sprite(root: &std::path::Path, provider: Provider, verify: bool) -> bool {
    use std::os::windows::fs::MetadataExt;
    let path = custom_path(root, provider);
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return false;
    }
    if !verify {
        return true;
    }
    if let Ok(mut reader) = std::fs::File::open(&path).and_then(crate::hd::Reader::open) {
        return (0..3).all(|i| reader.frame(i * crate::hd::COUNT).is_ok());
    }
    [
        CharacterState::Sleepy,
        CharacterState::Wilted,
        CharacterState::Panic,
    ]
    .into_iter()
    .all(|state| installed(&path, state).is_some())
}

use agentmochi_core::sprites::{Pack, store};

fn default_art(provider: Provider) -> Option<Pack> {
    Pack::for_provider(provider)
}

/// Keep just one current frame plus a two-frame channel. Dropping the receiver
/// cancels the reader even if it is blocked waiting to publish the next frame.
pub(crate) struct HdStream {
    rx: std::sync::mpsc::Receiver<(usize, Vec<u8>)>,
    current: usize,
    next: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl HdStream {
    fn from_file(path: &std::path::Path, state: CharacterState) -> Option<(Self, FrameSet)> {
        use std::os::windows::fs::MetadataExt;
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return None;
        }
        Self::from_handle(std::fs::File::open(path).ok()?, state)
    }
    fn from_handle(file: std::fs::File, state: CharacterState) -> Option<(Self, FrameSet)> {
        use crate::hd::*;
        use std::sync::atomic::Ordering;
        let clip = match state {
            CharacterState::Sleepy => 0,
            CharacterState::Wilted => 1,
            CharacterState::Panic => 2,
            _ => return None,
        };
        let mut reader = Reader::open(file).ok()?;
        let start = clip * COUNT;
        let first = reader.frame(start).ok()?;
        let (tx, rx) = std::sync::mpsc::sync_channel(2);
        let next = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let wanted = next.clone();
        std::thread::Builder::new()
            .name("sprite-read".into())
            .spawn(move || {
                let mut i = 1;
                while i < COUNT {
                    i = i.max(wanted.load(Ordering::Relaxed));
                    if i >= COUNT {
                        break;
                    }
                    let Ok(frame) = reader.frame(start + i) else {
                        break;
                    };
                    if tx.send((i, frame)).is_err() {
                        break;
                    }
                    i += 1;
                }
            })
            .ok()?;
        Some((
            Self {
                rx,
                current: 0,
                next,
            },
            FrameSet {
                width: SIDE as u16,
                height: SIDE as u16,
                delay_ms: 83,
                frames: vec![first],
                fallback: false,
            },
        ))
    }
    pub fn advance(&mut self, set: &mut FrameSet, index: usize) -> bool {
        use std::sync::{atomic::Ordering, mpsc::TryRecvError};
        self.next.store(index, Ordering::Relaxed);
        while self.current < index {
            match self.rx.try_recv() {
                Ok((n, frame)) => {
                    self.current = n;
                    set.frames[0] = frame
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        true
    }
    pub fn current(&self) -> usize {
        self.current
    }
}

type Animation = (Option<HdStream>, FrameSet);
fn load_pack(path: &std::path::Path, state: CharacterState) -> Option<Animation> {
    HdStream::from_file(path, state)
        .map(|(stream, set)| (Some(stream), set))
        .or_else(|| installed(path, state).map(|set| (None, set)))
}

fn resolve<T>(
    source: crate::interact::SpriteSource,
    custom: impl FnOnce(Provider) -> Option<T>,
    downloaded: impl FnOnce(Pack) -> Option<T>,
    legacy: impl FnOnce(Pack) -> Option<T>,
) -> Option<T> {
    use crate::interact::SpriteSource::*;
    let pack = match source {
        Downloaded(p) => return downloaded(p),
        Service(provider) => {
            if let Some(item) = custom(provider) {
                return Some(item);
            }
            default_art(provider)?
        }
        Gemini => Pack::Gemini,
        Doubao => Pack::Doubao,
        Qwen => Pack::Qwen,
    };
    downloaded(pack).or_else(|| legacy(pack))
}

pub(crate) fn animation(
    source: crate::interact::SpriteSource,
    state: CharacterState,
) -> Option<Animation> {
    let root = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("AgentMochi"));
    resolve(
        source,
        |provider| load_pack(&custom_path(root.as_ref()?, provider), state),
        |p| {
            HdStream::from_handle(store::playback(root.as_ref()?, p)?, state)
                .map(|(stream, set)| (Some(stream), set))
        },
        |p| {
            let dir = std::env::current_exe().ok()?.parent()?.join("alert-art");
            load_pack(&dir.join(p.filename()), state)
                .or_else(|| preview(p.info().id, state).map(|set| (None, set)))
        },
    )
}
fn preview(name: &str, state: CharacterState) -> Option<FrameSet> {
    std::env::current_exe().ok().and_then(|exe| {
        use std::io::Read;
        let dir = exe.parent()?.join("alert-art");
        let read = |filename: &str, count: usize| {
            let file = std::fs::File::open(dir.join(filename)).ok()?;
            let size = MCHI_HEADER_BYTES + 240 * 240 * 4 * count;
            if file.metadata().ok()?.len() != size as u64 {
                return None;
            }
            let mut bytes = vec![0; size];
            file.take(size as u64).read_exact(&mut bytes).ok()?;
            let set = decode_asset(&bytes).ok()?;
            (set.width == 240 && set.height == 240 && set.frames.len() == count).then_some(set)
        };
        let suffix = match state {
            CharacterState::Sleepy => "yawn",
            CharacterState::Wilted => "wilted",
            CharacterState::Panic => "panic",
            _ => return None,
        };
        let file = format!("{name}-{suffix}.mchi");
        read(&file, 30)
            .or_else(|| {
                if state == CharacterState::Sleepy {
                    read(&file, 16)
                } else {
                    None
                }
            })
            .or_else(|| read(&format!("{name}.mchi"), 3))
    })
}

/// 测试与加载器共用：解码失败时回退该服务的默认 `idle` 或程序化占位。
#[cfg(test)]
pub fn decode_or_fallback(provider: Provider, state: CharacterState, bytes: &[u8]) -> FrameSet {
    match decode_asset(bytes) {
        Ok(mut decoded) => {
            // 状态动作资源必须属于请求的服务；加载器本身按服务分发。
            decoded.fallback = false;
            decoded
        }
        Err(_) => {
            let sets = provider_sets(provider);
            let idle = if state == CharacterState::Idle {
                None
            } else {
                decode_asset(sets[0]).ok()
            };
            match idle {
                Some(mut set) => {
                    set.fallback = true;
                    set
                }
                None => procedural_fallback(provider, state),
            }
        }
    }
}

#[cfg(test)]
fn provider_color(provider: Provider) -> (u8, u8, u8) {
    match provider {
        Provider::ClaudeCode => (236, 139, 66),
        Provider::Codex => (180, 194, 212),
        Provider::Cursor => (60, 200, 190),
        Provider::GithubCopilot => (112, 202, 152),
        Provider::Deepseek => (58, 124, 224),
        Provider::Kimi => (214, 220, 238),
        Provider::Glm => (132, 92, 208),
        Provider::Siliconflow => (72, 190, 232),
        Provider::Openrouter => (196, 112, 176),
    }
}

#[cfg(test)]
fn state_color(state: CharacterState) -> (u8, u8, u8) {
    match state {
        CharacterState::Idle => (180, 190, 210),
        CharacterState::Sleepy => (246, 210, 110),
        CharacterState::Wilted => (230, 112, 112),
        CharacterState::Panic => (250, 150, 90),
        CharacterState::Error => (220, 100, 140),
        CharacterState::Recovered => (120, 228, 170),
    }
}

/// 最终回退：64×64 单帧纯色占位，不依赖任何外部文件。
#[cfg(test)]
pub fn procedural_fallback(provider: Provider, state: CharacterState) -> FrameSet {
    let width = 64u16;
    let height = 64u16;
    let (pr, pg, pb) = provider_color(provider);
    let (sr, sg, sb) = state_color(state);
    let mut frame = vec![0u8; usize::from(width) * usize::from(height) * 4];
    for y in 0..usize::from(height) {
        for x in 0..usize::from(width) {
            let dx = x as i32 - 32;
            let dy = y as i32 - 30;
            let dist2 = dx * dx + dy * dy;
            if dist2 <= 26 * 26 {
                let ring = dist2 >= 21 * 21;
                let (r, g, b) = if ring { (sr, sg, sb) } else { (pr, pg, pb) };
                let alpha = 255u8;
                let offset = (y * usize::from(width) + x) * 4;
                frame[offset] = (b as u16 * alpha as u16 / 255) as u8;
                frame[offset + 1] = (g as u16 * alpha as u16 / 255) as u8;
                frame[offset + 2] = (r as u16 * alpha as u16 / 255) as u8;
                frame[offset + 3] = alpha;
            }
        }
    }
    FrameSet {
        width,
        height,
        delay_ms: 2_000,
        frames: vec![frame],
        fallback: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn downloaded_preview_is_exact_and_real_alerts_preserve_custom_priority() {
        use crate::interact::SpriteSource::*;
        for p in Pack::ALL {
            let preview = Downloaded(p);
            assert_eq!(resolve(preview, |_| panic!(), Some, |_| panic!()), Some(p));
            assert_eq!(
                resolve::<Pack>(preview, |_| panic!(), |_| None, |_| panic!()),
                None
            );
            if let Some(provider) = p.info().provider {
                let src = Service(provider);
                assert_eq!(
                    resolve(src, |_| Some(1), |_| panic!(), |_| panic!()),
                    Some(1)
                );
                assert_eq!(resolve(src, |_| None, Some, |_| panic!()), Some(p));
                assert_eq!(resolve(src, |_| None, |_| None, Some), Some(p));
            }
        }
        assert_eq!(
            resolve::<Pack>(Service(Provider::Glm), |_| None, |_| panic!(), |_| panic!()),
            None
        );
    }

    #[test]
    fn default_art_never_selects_unapproved_studies() {
        assert_eq!(default_art(Provider::Codex), Some(Pack::ChatGpt));
        assert_eq!(default_art(Provider::Cursor), Some(Pack::Grok));
        for provider in [
            Provider::GithubCopilot,
            Provider::Glm,
            Provider::Siliconflow,
            Provider::Openrouter,
        ] {
            assert_eq!(default_art(provider), None);
        }
    }

    #[test]
    fn hd_checks_header_size_alpha_and_per_frame_crc() {
        use crate::hd::*;
        use std::io::{Seek, Write};
        let mut f = tempfile::NamedTempFile::new().unwrap();
        f.write_all(V2_HEADER).unwrap();
        let state = CharacterState::Sleepy;
        assert!(load_pack(f.path(), state).is_none());
        f.as_file().set_len(V2_LENGTH as u64).unwrap();
        let mut frame = vec![0; BYTES];
        for invalid in [true, false] {
            frame[0] = if invalid { 255 } else { 0 };
            f.seek(std::io::SeekFrom::Start(V2_HEADER.len() as u64))
                .unwrap();
            f.write_all(&crc32fast::hash(&frame).to_le_bytes()).unwrap();
            f.write_all(&frame).unwrap();
            if invalid {
                assert!(load_pack(f.path(), state).is_none());
            }
        }
        let (Some(mut stream), mut set) = load_pack(f.path(), state).unwrap() else {
            panic!()
        };
        let start = std::time::Instant::now();
        while stream.advance(&mut set, 1) {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::yield_now();
        }
        assert_eq!(stream.current(), 0);
        f.rewind().unwrap();
        f.write_all(b"bad").unwrap();
        assert!(load_pack(f.path(), state).is_none());
    }

    #[test]
    fn installed_clips_are_isolated_and_corruption_falls_back() {
        use std::io::{Seek, Write};
        let mut file = tempfile::NamedTempFile::new().unwrap();
        for n in 1u8..=3 {
            let mut data = b"MCHI".to_vec();
            for field in [1u16, 240, 240, 167, 30, 0] {
                data.extend(field.to_le_bytes());
            }
            data.resize(16 + 240 * 240 * 30 * 4, n);
            file.write_all(&crc32fast::hash(&data).to_le_bytes())
                .unwrap();
            file.write_all(&data).unwrap();
        }
        for (i, state) in [
            CharacterState::Sleepy,
            CharacterState::Wilted,
            CharacterState::Panic,
        ]
        .into_iter()
        .enumerate()
        {
            let clip = installed(file.path(), state).unwrap();
            assert_eq!(clip.frames[29][0], (i + 1) as u8);
        }
        file.seek(std::io::SeekFrom::Start(35)).unwrap();
        file.write_all(&[0]).unwrap();
        assert!(installed(file.path(), CharacterState::Sleepy).is_none());
        assert!(installed(file.path(), CharacterState::Panic).is_some());
        file.as_file().set_len(42).unwrap();
        assert!(installed(file.path(), CharacterState::Panic).is_none());
    }

    fn providers() -> [Provider; 9] {
        [
            Provider::ClaudeCode,
            Provider::Codex,
            Provider::Cursor,
            Provider::GithubCopilot,
            Provider::Deepseek,
            Provider::Kimi,
            Provider::Glm,
            Provider::Siliconflow,
            Provider::Openrouter,
        ]
    }

    fn states() -> [CharacterState; 6] {
        [
            CharacterState::Idle,
            CharacterState::Sleepy,
            CharacterState::Wilted,
            CharacterState::Panic,
            CharacterState::Error,
            CharacterState::Recovered,
        ]
    }

    #[test]
    #[ignore = "requires local preview art beside the test executable"]
    fn verify_all_alert_sequences() {
        for provider in providers() {
            let mut unique = HashSet::new();
            for state in [
                CharacterState::Sleepy,
                CharacterState::Wilted,
                CharacterState::Panic,
            ] {
                let clip =
                    preview(agentmochi_core::accounts::provider_key(provider), state).unwrap();
                assert_eq!(clip.delay_ms, 167);
                assert!(unique.insert(clip.frames[15].clone()));
                assert_eq!(
                    (clip.width, clip.height, clip.frames.len()),
                    (240, 240, 30),
                    "{provider:?}"
                );
                let mut seen = HashSet::new();
                for frame in &clip.frames {
                    assert!(seen.insert(frame), "{provider:?} duplicate frame");
                    assert!(
                        frame
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .filter(|p| p[3] > 128)
                            .count()
                            > 5000
                    );
                }
            }
        }
    }
    #[test]
    fn all_embedded_placeholders_decode_and_are_distinct_per_service_and_state() {
        let mut provider_hashes = HashSet::new();
        for provider in providers() {
            let idle = load_character(provider, CharacterState::Idle);
            assert!(!idle.fallback, "{provider:?}");
            assert_eq!((idle.width, idle.height), (64, 64));
            assert_eq!(idle.frames.len(), 6);
            assert_eq!(idle.delay_ms, 333);
            assert_eq!(idle.duration_ms(), 1_998);
            assert!(provider_hashes.insert(idle.frames[0].clone()));
            let mut state_hashes = HashSet::new();
            for state in states() {
                let set = load_character(provider, state);
                assert!(!set.fallback, "{provider:?} {state:?}");
                assert!(!set.frames.is_empty());
                assert!(
                    state_hashes.insert(set.frames[0].clone()),
                    "{provider:?} {state:?}"
                );
            }
        }
        assert_eq!(provider_hashes.len(), 9);
    }

    #[test]
    fn corrupt_assets_fall_back_to_default_character_without_panicking() {
        let bad_inputs: [&[u8]; 7] = [
            b"",
            b"BAD!",
            b"MCHI\x02\x00\x40\x00\x40\x00\x4d\x01\x06\x00\x00\x00",
            b"MCHI\x01\x00\x00\x00\x40\x00\x4d\x01\x06\x00\x00\x00",
            b"MCHI\x01\x00\x40\x00\x40\x00\x4d\x01\x06\x00\x00\x00",
            b"MCHI\x01\x00\x40\x00\x40\x00\x01\x00\x01\x00\x00\x00",
            b"MCHI\x01\x00\x40\x00\x40\x00\x4d\x01\x01\x00\x00\x00",
        ];
        for bad in bad_inputs {
            assert!(decode_asset(bad).is_err());
        }
        let valid = load_character(Provider::ClaudeCode, CharacterState::Wilted);
        assert!(!valid.fallback);
        // 篡改预乘 Alpha：颜色大于 Alpha 必须拒绝。
        let mut bytes = provider_sets(Provider::ClaudeCode)[2].to_vec();
        bytes[MCHI_HEADER_BYTES..MCHI_HEADER_BYTES + 4].copy_from_slice(&[255, 255, 255, 10]);
        assert_eq!(decode_asset(&bytes), Err(AssetError::Premultiplied));
        let fallback = decode_or_fallback(Provider::ClaudeCode, CharacterState::Wilted, &bytes);
        assert!(fallback.fallback);
        assert_eq!(fallback.frames.len(), 6);
        // 全部素材都损坏时仍得到可显示的程序化占位。
        let direct = procedural_fallback(Provider::Deepseek, CharacterState::Panic);
        assert!(direct.fallback);
        assert_eq!(direct.frames.len(), 1);
        assert_eq!(direct.frames[0].len(), 64 * 64 * 4);
    }

    #[test]
    fn event_kinds_map_to_expected_character_states() {
        assert_eq!(
            CharacterState::from_event(EventKind::Sleepy),
            CharacterState::Sleepy
        );
        assert_eq!(
            CharacterState::from_event(EventKind::Wilted),
            CharacterState::Wilted
        );
        assert_eq!(
            CharacterState::from_event(EventKind::Panic),
            CharacterState::Panic
        );
        assert_eq!(
            CharacterState::from_event(EventKind::Error),
            CharacterState::Error
        );
        assert_eq!(
            CharacterState::from_event(EventKind::Recovered),
            CharacterState::Recovered
        );
        assert!(crate::event_shows_character(EventKind::Sleepy));
        assert!(crate::event_shows_character(EventKind::Wilted));
        assert!(crate::event_shows_character(EventKind::Panic));
        assert!(!crate::event_shows_character(EventKind::Error));
        assert!(!crate::event_shows_character(EventKind::Recovered));
    }
}
