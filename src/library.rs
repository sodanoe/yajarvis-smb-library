// SPDX-License-Identifier: MIT
use crate::cover::{self, Cover};
use crate::folders::Tree;
use crate::grouping::{self, Mode, Plan};
use futures_util::StreamExt;
use lofty::{
    config::ParseOptions,
    file::{AudioFile, TaggedFileExt},
    probe::Probe,
    tag::{Accessor, ItemKey},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use smb::{
    Client, ClientConfig, Credentials, DirectoryOpenOptions, FileOpenOptions, Share, SharePath,
    ShareTarget,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    io::{self, Read, Seek, SeekFrom},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use symphonia::core::io::MediaSource;

pub const MAX_TRACKS: usize = 15000;
const MAX_ENTRIES: usize = 100000;
const MAX_DIRS: usize = 15000;
const TAG_BUDGET: u64 = 3 * 1024 * 1024;
const BLOCK: usize = 128 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(8);
pub const FORMATS: [&str; 10] = [
    "mp3", "flac", "ogg", "oga", "wav", "m4a", "m4b", "aac", "alac", "mp4",
];

#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub server: String,
    pub share: String,
    pub root: String,
    pub user: String,
    pub password: String,
    invalid_uri: bool,
}
impl Settings {
    pub fn from(v: &serde_json::Map<String, Value>) -> Self {
        let get = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let mut settings = Self {
            server: get("server").trim().to_owned(),
            share: get("share").trim().to_owned(),
            root: get("root")
                .trim()
                .replace('\\', "/")
                .trim_matches('/')
                .to_owned(),
            user: get("username").trim().to_owned(),
            password: get("password"),
            invalid_uri: false,
        };
        let uri = get("smb_uri");
        if !uri.trim().is_empty() {
            match parse_smb_uri(uri.trim()) {
                Some((server, share, root)) => {
                    // A legacy configuration with the identical endpoint
                    // keeps its original key and does not invalidate metadata.
                    if !(same_endpoint(&settings.server, &server)
                        && settings.share == share
                        && settings.root == root)
                    {
                        settings.server = server;
                    }
                    settings.share = share;
                    settings.root = root;
                }
                None => {
                    settings.invalid_uri = true;
                    settings.server.clear();
                    settings.share.clear();
                    settings.root.clear();
                }
            }
        }
        settings
    }
    pub fn valid(&self) -> Result<(), String> {
        if self.invalid_uri {
            return Err("Некорректный SMB-путь. Пример: smb://storage.example.test/share/Music (без логина, пароля и параметров)".into());
        }
        if self.server.is_empty()
            || self.server.len() > 253
            || self.server.contains(['/', '\\', '@'])
            || self
                .server
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("Укажите имя или IP SMB-сервера".into());
        }
        if !valid_part(&self.share) || self.user.is_empty() || self.password.is_empty() {
            return Err("Укажите шару, пользователя и пароль (доступ только на чтение)".into());
        }
        if !self.root.is_empty() && !valid_relative(&self.root) {
            return Err("Некорректная подпапка SMB".into());
        }
        Ok(())
    }
    pub fn key(&self) -> String {
        digest(&format!(
            "{}\0{}\0{}\0{}",
            self.server, self.share, self.root, self.user
        ))
    }
}
// Parse the raw path before URL normalization: encoded separators and
// dot-segments are rejected, not silently resolved to another directory.
fn decode_part(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    let bytes = raw.as_bytes();
    fn nibble(v: u8) -> Option<u8> {
        match v {
            b'0'..=b'9' => Some(v - b'0'),
            b'a'..=b'f' => Some(v - b'a' + 10),
            b'A'..=b'F' => Some(v - b'A' + 10),
            _ => None,
        }
    }
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = nibble(*bytes.get(i + 1)?)?;
            let lo = nibble(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let value = String::from_utf8(out).ok()?;
    valid_part(&value).then_some(value)
}
fn endpoint_parts(authority: &str, legacy: bool) -> Option<(String, u16)> {
    if authority.is_empty()
        || authority.len() > 253
        || authority.contains(['@', '/', '\\', '%', '?', '#'])
        || authority
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    fn port(s: &str) -> Option<u16> {
        if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u16>().ok().filter(|n| *n > 0)
    }
    if let Some(raw) = authority.strip_prefix('[') {
        let (host, tail) = raw.split_once(']')?;
        let ip = host.parse::<std::net::Ipv6Addr>().ok()?;
        let p = if tail.is_empty() {
            445
        } else {
            port(tail.strip_prefix(':')?)?
        };
        return Some((ip.to_string(), p));
    }
    if legacy && let Ok(ip) = authority.parse::<std::net::Ipv6Addr>() {
        return Some((ip.to_string(), 445));
    }
    let (host, p) = if let Some((host, raw)) = authority.split_once(':') {
        (host, port(raw)?)
    } else {
        (authority, 445)
    };
    let name = host.strip_suffix('.').unwrap_or(host);
    if name.is_empty()
        || name.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || !label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
    {
        return None;
    }
    if name.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        && name.contains('.')
        && name.parse::<std::net::Ipv4Addr>().is_err()
    {
        return None;
    }
    Some((host.to_ascii_lowercase(), p))
}
fn same_endpoint(a: &str, b: &str) -> bool {
    endpoint_parts(a, true)
        .zip(endpoint_parts(b, true))
        .is_some_and(|(a, b)| a == b)
}
fn parse_smb_uri(uri: &str) -> Option<(String, String, String)> {
    if uri.len() > 4096 || uri.contains(['?', '#', '\\']) || uri.chars().any(char::is_control) {
        return None;
    }
    let (scheme, rest) = uri.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("smb") {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    endpoint_parts(authority, false)?;
    // Exactly one optional trailing slash; reject empty components.
    let path = path.strip_suffix('/').unwrap_or(path);
    let mut parts = path.split('/').map(decode_part);
    let share = parts.next()??;
    let root = parts.collect::<Option<Vec<_>>>()?.join("/");
    if !root.is_empty() && !valid_relative(&root) {
        return None;
    }
    Some((authority.to_owned(), share, root))
}
pub fn digest(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
pub fn valid_part(p: &str) -> bool {
    !p.is_empty()
        && p != "."
        && p != ".."
        && p.len() <= 255
        && !p.contains(['\\', '/', ':'])
        && !p.chars().any(char::is_control)
}
pub fn valid_relative(p: &str) -> bool {
    p.len() <= 2048 && p.split('/').all(valid_part)
}
fn ext(p: &str) -> &str {
    p.rsplit_once('.').map(|(_, x)| x).unwrap_or("")
}
fn audio(p: &str) -> bool {
    FORMATS.iter().any(|f| ext(p).eq_ignore_ascii_case(f))
}
fn generic_error() -> String {
    "SMB недоступна: проверьте адрес, пароль, SMB2/3 и права чтения".into()
}

pub struct Connection {
    pub client: Client,
    pub share: Share,
}
impl Connection {
    pub async fn open(s: &Settings) -> Result<Self, String> {
        s.valid()?;
        // Never allow SMB1 or unauthenticated/unsigned sessions. No credential appears in errors.
        // On this crate an occasional generation decode-incoming error occurs during negotiation;
        // reconnect with a fresh client at most twice, never retry explicit authentication denial.
        let target = ShareTarget::new(&s.server, &s.share).map_err(|_| generic_error())?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        for attempt in 0..3 {
            let client = Client::with_config(ClientConfig {
                signing_required: true,
            });
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("SMB: превышено время подключения".into());
            }
            match tokio::time::timeout(
                remaining.min(Duration::from_secs(8)),
                client.connect_share(&target, Credentials::ntlm(&s.user, &s.password)),
            )
            .await
            {
                Ok(Ok(share)) => return Ok(Self { client, share }),
                result => {
                    let (message, retry) = match result {
                        Err(_) => ("SMB: превышено время подключения".to_owned(), true),
                        Ok(Err(e)) => {
                            let retry = e.network_failure().is_some()
                                || matches!(&e,smb::Error::InvalidState(reason) if reason.contains("decode-incoming"));
                            let msg = match e {
                                smb::Error::UnexpectedMessageStatus(n)
                                | smb::Error::ReceivedErrorMessage(n, _) => format!(
                                    "SMB: отказ сервера (код 0x{n:08X}); проверьте учётные данные и права"
                                ),
                                smb::Error::InvalidState(reason)
                                    if reason.contains("decode-incoming") =>
                                {
                                    "SMB: не удалось декодировать входящий пакет".to_owned()
                                }
                                smb::Error::SignatureVerificationFailed => {
                                    "SMB: ошибка проверки подписи".into()
                                }
                                smb::Error::SspiError(_) => {
                                    "SMB: ошибка аутентификации NTLM".into()
                                }
                                smb::Error::NegotiationError(_) => {
                                    "SMB: не удалось согласовать SMB2/3".into()
                                }
                                other => {
                                    if let Some(reason) = other.network_failure() {
                                        format!("SMB: сетевой сбой ({reason:?})")
                                    } else {
                                        format!(
                                            "SMB: ошибка протокола ({:?})",
                                            std::mem::discriminant(&other)
                                        )
                                    }
                                }
                            };
                            (msg, retry)
                        }
                        Ok(Ok(_)) => unreachable!(),
                    };
                    let _ = tokio::time::timeout(Duration::from_secs(1), client.close()).await;
                    if !retry || attempt == 2 || tokio::time::Instant::now() >= deadline {
                        return Err(message);
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
        }
        Err(generic_error())
    }
    pub async fn close(self) {
        let _ = tokio::time::timeout(IO_TIMEOUT, self.share.close()).await;
        let _ = tokio::time::timeout(IO_TIMEOUT, self.client.close()).await;
    }
    pub async fn reader(
        &self,
        path: &str,
        len: u64,
        budget: Option<u64>,
        cancel: Arc<AtomicBool>,
    ) -> Result<SmbReader, String> {
        if !valid_relative(path) {
            return Err("Недопустимый путь".into());
        }
        let p = SharePath::new(path).map_err(|_| generic_error())?;
        let file = self
            .share
            .open_file(
                &p,
                FileOpenOptions::open_existing().with_background_cleanup(),
            )
            .timeout(IO_TIMEOUT)
            .await
            .map_err(|_| generic_error())?;
        let actual = file
            .len()
            .timeout(IO_TIMEOUT)
            .await
            .map_err(|_| generic_error())?;
        if actual != len || actual == 0 {
            let _ = file.close().timeout(IO_TIMEOUT).await;
            return Err("Файл изменился, обновите медиатеку".into());
        }
        Ok(SmbReader {
            file: Some(file),
            runtime: tokio::runtime::Handle::current(),
            len,
            pos: 0,
            cache: Vec::new(),
            cache_start: 0,
            budget,
            cancel,
        })
    }
}

pub struct SmbReader {
    file: Option<smb::File>,
    runtime: tokio::runtime::Handle,
    len: u64,
    pos: u64,
    cache: Vec<u8>,
    cache_start: u64,
    budget: Option<u64>,
    cancel: Arc<AtomicBool>,
}
impl Read for SmbReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::other("cancelled"));
        }
        if out.is_empty() || self.pos >= self.len {
            return Ok(0);
        }
        if self.pos < self.cache_start || self.pos >= self.cache_start + self.cache.len() as u64 {
            let start = self.pos;
            let size = self.len.saturating_sub(start).min(BLOCK as u64);
            if let Some(b) = self.budget.as_mut() {
                if *b < size {
                    return Err(io::Error::other("metadata read budget"));
                }
                *b -= size;
            }
            let file = self
                .file
                .as_ref()
                .ok_or_else(|| io::Error::other("closed"))?;
            let result = self
                .runtime
                .block_on(async { file.read_at(start, size as u32).timeout(IO_TIMEOUT).await });
            self.cache = result
                .map_err(|_| io::Error::other("SMB read failed"))?
                .to_vec();
            self.cache_start = start;
            if self.cache.is_empty() {
                return Ok(0);
            }
        }
        let offset = (self.pos - self.cache_start) as usize;
        let n = out.len().min(self.cache.len() - offset);
        out[..n].copy_from_slice(&self.cache[offset..offset + n]);
        self.pos += n as u64;
        Ok(n)
    }
}
impl Seek for SmbReader {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        let target = match p {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::Current(n) => self.pos as i128 + n as i128,
            SeekFrom::End(n) => self.len as i128 + n as i128,
        };
        if target < 0 || target > self.len as i128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek outside audio file",
            ));
        }
        self.pos = target as u64;
        Ok(self.pos)
    }
}
impl MediaSource for SmbReader {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}
impl Drop for SmbReader {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            self.runtime.spawn(async move {
                let _ = file.close().timeout(IO_TIMEOUT).await;
            });
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Track {
    pub id: String,
    pub path: String,
    pub folder: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(default)]
    pub album_artist: String,
    #[serde(default)]
    pub genre: String,
    #[serde(default)]
    pub year: u32,
    pub track: u32,
    pub disc: u32,
    pub len: u64,
    pub written: u64,
    pub duration: f64,
    pub tagged: bool,
}
impl Track {
    pub fn ui(&self) -> Value {
        json!({"ID":self.id,"Title":self.title,"Author":self.artist,"Album":self.album,"AlbumArtist":self.album_artist,"Genre":self.genre,"Year":self.year,"Duration":self.duration,"Source":"smb-library"})
    }
    fn fallback(path: String, relative: &str, len: u64, written: u64) -> Self {
        let parts: Vec<&str> = relative.split('/').collect();
        let file = parts.last().copied().unwrap_or(relative);
        let stem = file.rsplit_once('.').map(|v| v.0).unwrap_or(file);
        let (num, title) = filename(stem);
        let mut dirs = parts[..parts.len().saturating_sub(1)].to_vec();
        let folder = dirs.join("/");
        let disc = dirs.last().and_then(|d| disc_num(d)).unwrap_or(0);
        if disc > 0 {
            dirs.pop();
        }
        let album = dirs.last().copied().unwrap_or("Без альбома").to_owned();
        let artist = if dirs.len() >= 2 {
            dirs[dirs.len() - 2].to_owned()
        } else {
            "Неизвестный исполнитель".to_owned()
        };
        let id = digest(&path);
        Self {
            id,
            path,
            folder,
            title,
            album_artist: artist.clone(),
            artist,
            album,
            genre: String::new(),
            year: 0,
            track: num,
            disc,
            len,
            written,
            duration: 0.0,
            tagged: false,
        }
    }
}
fn clean(s: Option<Cow<'_, str>>) -> Option<String> {
    s.and_then(|s| {
        let v: String = s
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        if v.is_empty() { None } else { Some(v) }
    })
}
fn disc_num(d: &str) -> Option<u32> {
    let s = d.to_lowercase();
    for prefix in ["disc", "disk", "cd", "диск"] {
        if let Some(t) = s.strip_prefix(prefix) {
            if let Ok(n) = t.trim_matches([' ', '-', '_']).parse::<u32>() {
                if n > 0 && n < 100 {
                    return Some(n);
                }
            }
        }
    }
    None
}
fn filename(s: &str) -> (u32, String) {
    let digits = s.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && digits <= 3 {
        let tail = &s[digits..];
        if tail.starts_with([' ', '-', '_', '.']) {
            let n = s[..digits].parse().unwrap_or(0);
            let t = tail.trim_start_matches([' ', '-', '_', '.']).trim();
            if !t.is_empty() {
                return (n, t.to_owned());
            }
        }
    }
    (0, s.trim().to_owned())
}
fn tags(mut track: Track, reader: SmbReader) -> Track {
    let result = Probe::new(reader)
        .options(
            ParseOptions::new()
                .read_properties(false)
                .read_cover_art(false),
        )
        .guess_file_type()
        .ok()
        .and_then(|p| p.read().ok());
    if let Some(t) = result {
        if let Some(tag) = t.primary_tag().or_else(|| t.first_tag()) {
            if let Some(v) = clean(tag.title()) {
                track.title = v;
                track.tagged = true;
            }
            if let Some(v) = clean(
                tag.artist()
                    .or_else(|| tag.get_string(ItemKey::AlbumArtist).map(Cow::Borrowed)),
            ) {
                track.artist = v;
                track.tagged = true;
            }
            if let Some(v) = clean(tag.album()) {
                track.album = v;
                track.tagged = true;
            }
            track.album_artist = clean(tag.get_string(ItemKey::AlbumArtist).map(Cow::Borrowed))
                .unwrap_or_else(|| track.artist.clone());
            if let Some(v) = clean(tag.genre()) {
                track.genre = v;
            }
            if let Some(v) = tag
                .get_string(ItemKey::Year)
                .or_else(|| tag.get_string(ItemKey::RecordingDate))
                .and_then(|v| v.get(..4))
                .and_then(|v| v.parse::<u32>().ok())
            {
                track.year = v;
            }
            if let Some(v) = tag.track() {
                if v > 0 {
                    track.track = v;
                }
            }
            if let Some(v) = tag.disk() {
                if v > 0 {
                    track.disc = v;
                }
            }
        }
        track.duration = t.properties().duration().as_secs_f64();
    }
    track
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(skip)]
    folder_tree: OnceLock<Arc<Tree>>,
    #[serde(skip)]
    folder_grouping: OnceLock<Arc<Plan>>,
    #[serde(skip)]
    grouping: OnceLock<Arc<Plan>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub covers: BTreeMap<String, Cover>,
    pub config_key: String,
    pub tracks: Vec<Track>,
    pub skipped: u32,
    pub truncated: bool,
}
impl Index {
    pub fn folder_tree(&self, root: &str) -> &Tree {
        self.folder_tree
            .get_or_init(|| Arc::new(Tree::build(self, root)))
    }
    pub fn cover(&self, t: &Track) -> Option<&Cover> {
        self.covers
            .get(&t.folder)
            .or_else(|| disc_parent(&t.folder).and_then(|p| self.covers.get(p)))
    }
    pub fn track_ui(&self, t: &Track, big: bool) -> Value {
        let mut v = t.ui();
        if let Some(c) = self.cover(t) {
            v[if big { "Art" } else { "Thumb" }] = json!(if big { &c.art } else { &c.thumb });
        }
        v
    }
    pub fn track_list<'a>(&self, tracks: impl Iterator<Item = &'a Track>) -> Vec<Value> {
        // "items" and "tracks" duplicate the list in the API2 response.
        // Art never removes metadata rows or exceeds the 4MiB frame.
        let mut budget = 1_000_000usize;
        tracks
            .map(|t| {
                let mut v = t.ui();
                if let Some(c) = self.cover(t) {
                    let cost = c.thumb.len() + 16;
                    if cost <= budget {
                        v["Thumb"] = json!(&c.thumb);
                        budget -= cost;
                    }
                }
                v
            })
            .collect()
    }
    fn plan(&self, mode: Mode) -> &Plan {
        match mode {
            Mode::Tags => self
                .grouping
                .get_or_init(|| Arc::new(Plan::build(&self.tracks))),
            Mode::Folders => self
                .folder_grouping
                .get_or_init(|| Arc::new(Plan::build_folders(&self.tracks))),
        }
    }
    pub fn groups(&self, mode: Mode) -> BTreeMap<String, (String, String, Vec<&Track>)> {
        self.plan(mode)
            .groups
            .iter()
            .map(|(id, g)| {
                (
                    id.clone(),
                    (
                        g.title.clone(),
                        g.author.clone(),
                        g.indices.iter().map(|&i| &self.tracks[i]).collect(),
                    ),
                )
            })
            .collect()
    }
    pub fn group(&self, id: &str, mode: Mode) -> Option<(String, String, Vec<&Track>)> {
        self.plan(mode)
            .groups
            .get(id)
            .or_else(|| self.plan(mode.other()).groups.get(id))
            .map(|g| {
                (
                    g.title.clone(),
                    g.author.clone(),
                    g.indices.iter().map(|&i| &self.tracks[i]).collect(),
                )
            })
    }
    pub fn search(&self, q: &str) -> Vec<Track> {
        let normalized = grouping::key(q);
        let terms: Vec<&str> = normalized.split_whitespace().collect();
        let plan = self.plan(Mode::Tags);
        self.tracks
            .iter()
            .enumerate()
            .filter(|(i, x)| {
                let all = format!(
                    "{} {} {} {} {} {} {}",
                    x.title,
                    x.artist,
                    x.album,
                    x.folder,
                    x.album_artist,
                    x.genre,
                    plan.search_aliases[*i].as_deref().unwrap_or("")
                );
                let all = grouping::key(&all);
                terms.iter().all(|t| all.contains(t))
            })
            .take(100)
            .map(|(_, t)| t.clone())
            .collect()
    }
}
#[derive(Default)]
pub struct ScanProgress {
    pub found: AtomicUsize,
    pub processed: AtomicUsize,
    pub folders: AtomicUsize,
    pub tagged: AtomicUsize,
    pub cached: AtomicUsize,
    pub errors: AtomicUsize,
    pub reading_tags: AtomicBool,
    pub reading_covers: AtomicBool,
    pub cover_total: AtomicUsize,
    pub cover_done: AtomicUsize,
    pub cover_found: AtomicUsize,
}
impl ScanProgress {
    pub fn message(&self) -> String {
        let n = |x: &AtomicUsize| x.load(Ordering::Relaxed);
        if self.reading_covers.load(Ordering::Acquire) {
            format!(
                "Теги: обработано {}/{} треков (с тегами {}, из кеша {}); обложки {}/{} папок, найдено {}",
                n(&self.processed),
                n(&self.found),
                n(&self.tagged),
                n(&self.cached),
                n(&self.cover_done),
                n(&self.cover_total),
                n(&self.cover_found)
            )
        } else if self.reading_tags.load(Ordering::Acquire) {
            format!(
                "Теги: обработано {}/{} треков (с тегами {}, из кеша {}); папок {}; ошибок {}",
                n(&self.processed),
                n(&self.found),
                n(&self.tagged),
                n(&self.cached),
                n(&self.folders),
                n(&self.errors)
            )
        } else {
            format!(
                "Ищу файлы: найдено {} треков, проверено {} папок, ошибок {}",
                n(&self.found),
                n(&self.folders),
                n(&self.errors)
            )
        }
    }
}
pub(crate) fn disc_parent(folder: &str) -> Option<&str> {
    let (parent, leaf) = folder.rsplit_once('/').unwrap_or(("", folder));
    disc_num(leaf).map(|_| parent)
}
#[derive(Clone)]
struct CoverCandidate {
    path: String,
    len: u64,
    written: u64,
    rank: u8,
}
struct Candidate {
    path: String,
    relative: String,
    len: u64,
    written: u64,
}
pub async fn scan(
    s: Settings,
    old: Arc<Index>,
    cancel: Arc<AtomicBool>,
    progress: Arc<ScanProgress>,
) -> Result<Index, String> {
    let con = Connection::open(&s).await?;
    let result = scan_connected(&con, &s, &old, cancel, progress).await;
    con.close().await;
    result
}
async fn scan_connected(
    con: &Connection,
    s: &Settings,
    old: &Index,
    cancel: Arc<AtomicBool>,
    progress: Arc<ScanProgress>,
) -> Result<Index, String> {
    let mut idx = Index {
        config_key: s.key(),
        ..Default::default()
    };
    let same_source = old.config_key == idx.config_key;
    let mut prior: HashMap<_, _> = if same_source {
        old.tracks
            .iter()
            .map(|track| (track.path.as_str(), track))
            .collect()
    } else {
        HashMap::new()
    };
    let mut stack = vec![(s.root.clone(), String::new(), 0usize)];
    let mut dirs = 0usize;
    let mut entries = 0usize;
    let mut candidates = Vec::<Candidate>::new();
    let mut cover_candidates = BTreeMap::<String, Vec<CoverCandidate>>::new();
    // Complete discovery before reading tags, so the second phase has an exact denominator.
    while let Some((path, rel, depth)) = stack.pop() {
        if cancel.load(Ordering::Acquire) {
            return Err("Сканирование отменено".into());
        }
        if depth > 32 {
            idx.truncated = true;
            continue;
        }
        if dirs >= MAX_DIRS {
            idx.truncated = true;
            break;
        }
        dirs += 1;
        progress.folders.store(dirs, Ordering::Relaxed);
        let sp = SharePath::new(if path.is_empty() { "." } else { &path })
            .map_err(|_| generic_error())?;
        let dir = match con
            .share
            .open_directory(
                &sp,
                DirectoryOpenOptions::open_existing().with_background_cleanup(),
            )
            .timeout(IO_TIMEOUT)
            .await
        {
            Ok(d) => d,
            Err(_) => {
                if depth == 0 {
                    return Err(generic_error());
                }
                idx.skipped += 1;
                progress.errors.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };
        let mut listing = Vec::new();
        let mut bad = false;
        {
            let mut stream = dir.entries("*");
            while listing.len() < MAX_ENTRIES.saturating_sub(entries) + 1 {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                match tokio::time::timeout(IO_TIMEOUT, stream.next()).await {
                    Ok(Some(Ok(e))) => listing.push(e),
                    Ok(None) => break,
                    _ => {
                        bad = true;
                        break;
                    }
                }
            }
        }
        let _ = dir.close().timeout(IO_TIMEOUT).await;
        if bad {
            if depth == 0 {
                return Err(generic_error());
            }
            idx.skipped += 1;
            progress.errors.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        for e in listing {
            if cancel.load(Ordering::Acquire) {
                return Err("Сканирование отменено".into());
            }
            entries += 1;
            if entries > MAX_ENTRIES || candidates.len() >= MAX_TRACKS {
                idx.truncated = true;
                break;
            }
            if e.is_reparse_point() || !valid_part(e.name()) {
                continue;
            }
            let full = if path.is_empty() {
                e.name().to_owned()
            } else {
                format!("{}/{}", path, e.name())
            };
            let relpath = if rel.is_empty() {
                e.name().to_owned()
            } else {
                format!("{}/{}", rel, e.name())
            };
            if !valid_relative(&full) {
                continue;
            }
            if e.is_directory() {
                if dirs + stack.len() < MAX_DIRS {
                    stack.push((full, relpath, depth + 1));
                } else {
                    idx.truncated = true;
                }
                continue;
            }
            if e.len() == 0 {
                continue;
            }
            let modified = e
                .written()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if let Some(rank) = cover::rank(e.name()).filter(|_| e.len() <= cover::MAX_SOURCE) {
                let list = cover_candidates.entry(rel.clone()).or_default();
                list.push(CoverCandidate {
                    path: full,
                    len: e.len(),
                    written: modified,
                    rank,
                });
                list.sort_by_key(|c| (c.rank, c.path.to_lowercase(), c.path.clone()));
                list.truncate(3);
                continue;
            }
            if !audio(e.name()) {
                continue;
            }
            candidates.push(Candidate {
                path: full,
                relative: relpath,
                len: e.len(),
                written: modified,
            });
            progress.found.store(candidates.len(), Ordering::Relaxed);
        }
        if entries > MAX_ENTRIES || candidates.len() >= MAX_TRACKS {
            if !stack.is_empty() {
                idx.truncated = true;
            }
            break;
        }
    }
    progress.reading_tags.store(true, Ordering::Release);
    // Keep already cached entries without reopening them; only new or changed files are read.
    for c in candidates {
        if cancel.load(Ordering::Acquire) {
            return Err("Сканирование отменено".into());
        }
        let cached = prior
            .remove(c.path.as_str())
            .filter(|t| t.len == c.len && t.written == c.written)
            .cloned();
        let t = if let Some(t) = cached {
            progress.cached.fetch_add(1, Ordering::Relaxed);
            t
        } else {
            let fallback = Track::fallback(c.path.clone(), &c.relative, c.len, c.written);
            match con
                .reader(&c.path, c.len, Some(TAG_BUDGET), cancel.clone())
                .await
            {
                Ok(r) => tokio::task::spawn_blocking(move || tags(fallback, r))
                    .await
                    .map_err(|_| "Ошибка чтения тегов")?,
                Err(_) => {
                    idx.skipped += 1;
                    progress.errors.fetch_add(1, Ordering::Relaxed);
                    fallback
                }
            }
        };
        if t.tagged {
            progress.tagged.fetch_add(1, Ordering::Relaxed);
        }
        idx.tracks.push(t);
        progress
            .processed
            .store(idx.tracks.len(), Ordering::Relaxed);
    }
    let mut wanted = std::collections::BTreeSet::new();
    for t in &idx.tracks {
        wanted.insert(t.folder.clone());
        if let Some(parent) = disc_parent(&t.folder) {
            wanted.insert(parent.to_owned());
        }
    }
    progress.reading_covers.store(true, Ordering::Release);
    progress.cover_total.store(wanted.len(), Ordering::Relaxed);
    let mut remaining = cover::MAX_CACHE;
    let mut read_budget = cover::MAX_READ_TOTAL;
    for folder in wanted {
        if cancel.load(Ordering::Acquire) {
            return Err("Сканирование отменено".into());
        }
        if let Some(list) = cover_candidates.remove(&folder) {
            for c in list {
                let got = if let Some(cached) = old.covers
                    .get(&folder)
                    .filter(|cover| same_source && cover.matches(&c.path, c.len, c.written))
                {
                    Some(cached.clone())
                } else if c.len <= read_budget {
                    read_budget -= c.len;
                    match con
                        .reader(&c.path, c.len, Some(c.len), cancel.clone())
                        .await
                    {
                        Ok(mut reader) => tokio::task::spawn_blocking(move || {
                            let mut bytes = Vec::with_capacity(c.len as usize);
                            reader.read_to_end(&mut bytes).ok()?;
                            cover::encode(c.path, c.len, c.written, &bytes)
                        })
                        .await
                        .ok()
                        .flatten(),
                        Err(_) => None,
                    }
                } else {
                    None
                };
                if let Some(got) = got {
                    let cost = got.bytes();
                    if cost <= remaining {
                        remaining -= cost;
                        idx.covers.insert(folder.clone(), got);
                    }
                    break;
                }
            }
        }
        progress.cover_done.fetch_add(1, Ordering::Relaxed);
        progress
            .cover_found
            .store(idx.covers.len(), Ordering::Relaxed);
    }
    idx.tracks.sort_by_key(|t| {
        (
            t.artist.to_lowercase(),
            t.album.to_lowercase(),
            t.disc,
            t.track,
            t.title.to_lowercase(),
            t.path.clone(),
        )
    });
    Ok(idx)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smb_uri_safe_and_legacy_identity() {
        let old = json!({"server":"Storage.example.test","share":"library","root":"Моя музыка/Albums","username":"lab","password":"test"});
        let before = Settings::from(old.as_object().unwrap());
        let mut map = old.as_object().unwrap().clone();
        map.insert(
            "smb_uri".into(),
            json!("smb://storage.example.test:445/library/Моя%20музыка/Albums/"),
        );
        let after = Settings::from(&map);
        assert!(after.valid().is_ok() && before == after && before.key() == after.key());
        let f = json!({"smb_uri":"smb://[::1]:1445/Music/%D0%9A%D0%BB%D1%91%D0%BD","username":"lab","password":"test"});
        let cfg = Settings::from(f.as_object().unwrap());
        assert_eq!(
            (&cfg.server[..], &cfg.share[..], &cfg.root[..]),
            ("[::1]:1445", "Music", "Клён")
        );
        assert!(cfg.valid().is_ok());
        for raw in [
            "http://host/share",
            "smb://host",
            "smb://host/",
            "smb://user:pass@host/share",
            "smb://host/share/..",
            "smb://host/share/%2e%2e",
            "smb://host/share/%2Foutside",
            "smb://host/share/%5Coutside",
            "smb://host/share/%00",
            "smb://host/share/%FF",
            "smb://host/share/%xx",
            "smb://host/share//x",
            "smb://host/share?q=1",
            "smb://host/share#x",
            "smb://host:0/share",
            "smb://host:65536/share",
            "smb://host:/share",
            "smb://[::1]junk/share",
            "smb://::1/share",
            "smb://127.1/share",
            "smb://host\\share/Music",
        ] {
            map.insert("smb_uri".into(), json!(raw));
            let bad = Settings::from(&map);
            assert!(bad.valid().is_err() && bad.server.is_empty(), "{raw}");
        }
        map.insert("smb_uri".into(), json!(""));
        assert!(Settings::from(&map) == before);
    }
    #[test]
    fn fallback_metadata() {
        let t = Track::fallback(
            "Music/Artist/Album/CD 2/03 - Song.flac".into(),
            "Artist/Album/CD 2/03 - Song.flac",
            10,
            1,
        );
        assert_eq!(
            (
                t.artist.as_str(),
                t.album.as_str(),
                t.title.as_str(),
                t.disc,
                t.track
            ),
            ("Artist", "Album", "Song", 2, 3)
        );
        assert_eq!(filename("1979"), (0, "1979".into()));
    }
    #[test]
    fn path_validation() {
        for p in ["../bad", "/root", "a//b", "a/./b", "a/..", "a\\b", "disk:C"] {
            assert!(!valid_relative(p), "{p}");
        }
        assert!(valid_relative("Русский артист/Альбом/01. Песня.mp3"))
    }
    #[test]
    fn search_and_groups() {
        let t = Track::fallback(
            "Artist/A/01 - Song.mp3".into(),
            "Artist/A/01 - Song.mp3",
            1,
            1,
        );
        let i = Index {
            tracks: vec![t],
            ..Default::default()
        };
        assert_eq!(i.search("artist song").len(), 1);
        assert_eq!(i.groups(Mode::Tags).len(), 3);
    }
}
