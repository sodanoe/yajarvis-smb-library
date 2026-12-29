// SPDX-License-Identifier: MIT
mod audio;
mod cover;
mod folders;
mod grouping;
mod library;
use audio::{Frame, Output};
use grouping::Mode;
use jarvis_plugin_sdk::{
    Map, Plugin, Response, Value, json,
    process::{self, HostLink, Init},
};
use library::{Connection, Index, Settings, Track};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex as AsyncMutex, mpsc},
    task::JoinHandle,
};
const QUEUE_LIMIT: usize = 250;
const CACHE_LIMIT: u64 = 32 * 1024 * 1024;
type Shared = Arc<Mutex<State>>;
#[derive(Default)]
struct Player {
    queue: Vec<Track>,
    at: usize,
    playing: bool,
    active: bool,
    paused: bool,
    pos: f64,
    duration: f64,
    status: String,
    repeat: String,
    generation: u64,
}
impl Player {
    fn current(&self) -> Option<&Track> {
        self.queue.get(self.at)
    }
    fn remote(&self, index: &Index) -> Value {
        let mut cur = self
            .current()
            .map(|t| index.track_ui(t, true))
            .unwrap_or(Value::Null);
        if !cur.is_null() && self.duration > 0.0 {
            cur["Duration"] = json!(self.duration);
        }
        json!({"active":self.active,"playing":self.playing,"paused":self.paused,"cur":cur,"pos":self.pos,"dur":self.duration,"status":self.status,"repeat":self.repeat=="one"})
    }
    fn snapshot(&self, index: &Index) -> Value {
        let next = index.track_list(self.queue.iter().skip(self.at.saturating_add(1)));
        let mut s = self.remote(index);
        // API2 Remote ("cur") is consumed by the core state bridge; the
        // provider snapshot is returned as-is by /api/music, whose panel
        // playback widget expects "track". Preserve both contracts here.
        s["track"] = s["cur"].clone();
        s["next"] = json!(next);
        s["history"] = json!([]);
        s["can_reorder"] = json!(false);
        s["can_like"] = json!(false);
        s["can_next"] = json!(self.at + 1 < self.queue.len() || self.repeat != "off");
        s["repeat_mode"] = json!(if self.repeat.is_empty() {
            "off"
        } else {
            &self.repeat
        });
        s
    }
}
struct State {
    mode: Mode,
    cfg: Settings,
    index: Arc<Index>,
    scan_status: String,
    scan_cancel: Option<Arc<AtomicBool>>,
    scan_progress: Option<Arc<library::ScanProgress>>,
    play_cancel: Option<Arc<AtomicBool>>,
    player: Player,
    revision: u64,
}
#[derive(Clone)]
struct App {
    state: Shared,
    host: HostLink,
    gain: Arc<AtomicU32>,
    serial: Arc<AsyncMutex<Option<JoinHandle<()>>>>,
    data: PathBuf,
}
impl App {
    fn new(init: Init, host: HostLink) -> Self {
        let cfg = Settings::from(&init.settings);
        let mode = Mode::from_setting(init.settings.get("grouping_mode").and_then(Value::as_str));
        let data = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let index = read_cache(&data, &cfg).unwrap_or_default();
        let count = index.tracks.len();
        Self {
            state: Arc::new(Mutex::new(State {
                mode,
                cfg,
                index: Arc::new(index),
                scan_status: format!("Треков в медиатеке: {count}"),
                scan_cancel: None,
                scan_progress: None,
                play_cancel: None,
                player: Player {
                    repeat: "off".into(),
                    ..Default::default()
                },
                revision: 0,
            })),
            host,
            gain: Arc::new(AtomicU32::new(1f32.to_bits())),
            serial: Arc::new(AsyncMutex::new(None)),
            data,
        }
    }
    fn state(&self) -> Value {
        let s = self.state.lock().unwrap();
        s.player.remote(&s.index)
    }
    fn response(&self, value: Value) -> Result<Value, String> {
        Ok(json!({"value":value,"state":self.state()}))
    }
    fn fail(&self, msg: impl Into<String>) -> Result<Value, String> {
        Ok(json!({"error":msg.into(),"state":self.state()}))
    }
    fn status(&self) -> String {
        {
            let s = self.state.lock().unwrap();
            s.scan_progress
                .as_ref()
                .map(|p| p.message())
                .unwrap_or_else(|| format!("{}; группировка {}", s.scan_status, s.mode.label()))
        }
    }
    fn scan_now(&self) -> Result<String, String> {
        let (cfg, old, rev, cancel, progress) = {
            let mut s = self.state.lock().unwrap();
            s.cfg.valid()?;
            if s.scan_cancel.is_some() {
                return Ok(s
                    .scan_progress
                    .as_ref()
                    .map(|p| p.message())
                    .unwrap_or_else(|| "Сканирование уже выполняется".into()));
            }
            let cancel = Arc::new(AtomicBool::new(false));
            s.scan_cancel = Some(cancel.clone());
            let progress = Arc::new(library::ScanProgress::default());
            s.scan_progress = Some(progress.clone());
            s.scan_status = "Сканирую папки и теги…".into();
            (
                s.cfg.clone(),
                Arc::clone(&s.index),
                s.revision,
                cancel,
                progress,
            )
        };
        let app = self.clone();
        tokio::spawn(async move {
            let result = library::scan(cfg, old, cancel.clone(), progress.clone()).await;
            let mut s = app.state.lock().unwrap();
            if s.revision != rev || cancel.load(Ordering::Acquire) {
                return;
            }
            s.scan_cancel = None;
            s.scan_progress = None;
            match result {
                Ok(index) => {
                    s.scan_status = format!(
                        "Готово: треков {}, папок {}, из кеша {}, тегов {}, обложек {}, ошибок {}{}",
                        index.tracks.len(),
                        progress.folders.load(Ordering::Relaxed),
                        progress.cached.load(Ordering::Relaxed),
                        progress.tagged.load(Ordering::Relaxed),
                        index.covers.len(),
                        index.skipped,
                        if index.truncated {
                            " (достигнут лимит)"
                        } else {
                            ""
                        }
                    );
                    match save_cache(&app.data, &index) {
                        Ok(true) => {}
                        Ok(false) => s
                            .scan_status
                            .push_str("; кеш тегов сохранён, обложки превышают лимит кеша"),
                        Err(_) => s.scan_status.push_str("; кеш не сохранён"),
                    }
                    s.index = Arc::new(index);
                }
                Err(e) => s.scan_status = e,
            }
        });
        Ok("Сканирование запущено; обновите вкладку плеера после завершения.".into())
    }
    async fn notify_state(&self) {
        let s = self.state();
        let _ = self
            .host
            .call("music.state", s, Duration::from_secs(2))
            .await;
    }
    async fn stop_worker(&self, slot: &mut Option<JoinHandle<()>>) {
        {
            let mut s = self.state.lock().unwrap();
            s.player.generation = s.player.generation.wrapping_add(1);
            if let Some(c) = s.play_cancel.take() {
                c.store(true, Ordering::Release)
            }
        }
        if let Some(mut job) = slot.take() {
            if tokio::time::timeout(Duration::from_secs(5), &mut job)
                .await
                .is_err()
            {
                job.abort();
                let _ = job.await;
            }
        }
    }
    async fn start(&self, tracks: Vec<Track>, index: usize, pos: f64) -> Result<Value, String> {
        if tracks.is_empty() || index >= tracks.len() {
            return self.fail("Трек не найден. Обновите медиатеку.");
        }
        let mut serial = self.serial.lock().await;
        self.stop_worker(&mut serial).await;
        let (cfg, generation, cancel, cur) = {
            let mut s = self.state.lock().unwrap();
            s.cfg.valid()?;
            let repeat = if s.player.repeat.is_empty() {
                "off".into()
            } else {
                s.player.repeat.clone()
            };
            let generation = s.player.generation;
            let track = tracks[index].clone();
            s.player = Player {
                queue: tracks,
                at: index,
                active: true,
                playing: false,
                paused: false,
                pos,
                duration: track.duration,
                status: "Подключаюсь к SMB…".into(),
                repeat,
                generation,
            };
            let cancel = Arc::new(AtomicBool::new(false));
            s.play_cancel = Some(cancel.clone());
            (s.cfg.clone(), generation, cancel, track)
        };
        let app = self.clone();
        *serial = Some(tokio::spawn(async move {
            app.worker(cfg, generation, cancel).await;
        }));
        let ui = self.state.lock().unwrap().index.track_ui(&cur, true);
        self.response(json!({"track":ui}))
    }
    async fn worker(&self, cfg: Settings, generation: u64, cancel: Arc<AtomicBool>) {
        let con = match Connection::open(&cfg).await {
            Ok(x) => x,
            Err(e) => {
                self.finish_generation(generation, e).await;
                return;
            }
        };
        loop {
            if cancel.load(Ordering::Acquire) {
                break;
            }
            let (track, pos) = {
                let s = self.state.lock().unwrap();
                if s.player.generation != generation {
                    break;
                }
                match s.player.current() {
                    Some(t) => (t.clone(), s.player.pos),
                    None => break,
                }
            };
            let result = self
                .play_one(&con, &track, pos, generation, cancel.clone())
                .await;
            if cancel.load(Ordering::Acquire) {
                break;
            }
            if let Err(e) = result {
                self.finish_generation(generation, e).await;
                break;
            }
            let next = {
                let mut s = self.state.lock().unwrap();
                if s.player.generation != generation {
                    break;
                }
                let p = &mut s.player;
                if p.repeat == "one" {
                    p.pos = 0.0;
                    true
                } else if p.at + 1 < p.queue.len() {
                    p.at += 1;
                    p.pos = 0.0;
                    true
                } else if p.repeat == "all" && !p.queue.is_empty() {
                    p.at = 0;
                    p.pos = 0.0;
                    true
                } else {
                    p.active = false;
                    p.playing = false;
                    p.paused = false;
                    p.status = "Воспроизведение завершено".into();
                    false
                }
            };
            if next {
                let mut s = self.state.lock().unwrap();
                if s.player.generation != generation {
                    break;
                }
                let duration = s.player.current().map(|t| t.duration).unwrap_or(0.0);
                s.player.duration = duration;
                // Keep provider active between tracks, but don't report a
                // new track playing before its first PCM frame.
                s.player.playing = false;
                s.player.status = "Подключаюсь к SMB…".into();
            }
            self.notify_state().await;
            if !next {
                break;
            }
        }
        con.close().await;
    }
    async fn finish_generation(&self, generation: u64, msg: String) {
        {
            let mut s = self.state.lock().unwrap();
            if s.player.generation != generation {
                return;
            }
            let p = &mut s.player;
            p.active = false;
            p.playing = false;
            p.paused = false;
            p.status = msg;
        }
        self.notify_state().await;
    }
    async fn play_one(
        &self,
        con: &Connection,
        track: &Track,
        start: f64,
        generation: u64,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), String> {
        let reader = con
            .reader(&track.path, track.len, None, cancel.clone())
            .await?;
        let (tx, mut rx) = mpsc::channel(5);
        let extension = track
            .path
            .rsplit_once('.')
            .map(|x| x.1.to_ascii_lowercase())
            .unwrap_or_default();
        let work_cancel = cancel.clone();
        tokio::task::spawn_blocking(move || {
            audio::decode(reader, extension, start, tx, work_cancel)
        });
        let mut output = Output::new(self.host.clone());
        let mut pos = start;
        let mut duration = track.duration;
        let mut started = false;
        let mut since = 0.0;
        let result = loop {
            if cancel.load(Ordering::Acquire) {
                break Ok(());
            }
            let frame = tokio::select! {f=rx.recv()=>f,_=tokio::time::sleep(Duration::from_millis(100))=>continue};
            match frame {
                Some(Frame::Start {
                    pos: p,
                    duration: d,
                }) => {
                    pos = p;
                    duration = d;
                }
                Some(Frame::Pcm(data)) => {
                    if cancel.load(Ordering::Acquire) {
                        break Ok(());
                    }
                    let elapsed = data.len() as f64 / 192000.0;
                    if let Err(e) = output.data(data, &self.gain).await {
                        break Err(e);
                    }
                    pos += elapsed;
                    since += elapsed;
                    {
                        let mut s = self.state.lock().unwrap();
                        if s.player.generation != generation {
                            break Ok(());
                        }
                        let p = &mut s.player;
                        p.playing = true;
                        p.active = true;
                        p.paused = false;
                        p.pos = pos;
                        p.duration = duration;
                        p.status = format!("Играет «{}»", track.title);
                    }
                    if !started {
                        let ui = self.state.lock().unwrap().index.track_ui(&track, true);
                        let _ = self
                            .host
                            .call("music.play", json!({"track":ui}), Duration::from_secs(2))
                            .await;
                        self.notify_state().await;
                        started = true;
                        since = 0.0;
                    } else if since >= 1.0 {
                        self.notify_state().await;
                        since = 0.0;
                    }
                }
                Some(Frame::End(res)) => break res,
                None => break Err("Поток остановлен до завершения".into()),
            }
        };
        drop(rx);
        output
            .finish(result.is_ok() && !cancel.load(Ordering::Acquire))
            .await;
        result
    }
    async fn pause_stop(&self, pause: bool) -> Result<Value, String> {
        let mut serial = self.serial.lock().await;
        self.stop_worker(&mut serial).await;
        {
            let mut s = self.state.lock().unwrap();
            let p = &mut s.player;
            p.playing = false;
            p.paused = pause && p.current().is_some();
            p.active = p.paused;
            p.status = if p.paused {
                "Пауза".into()
            } else {
                "Остановлено".into()
            };
            if !pause {
                p.pos = 0.0;
            }
        }
        self.response(Value::Null)
    }
    // Third-party native library rows carry only an action ID; the panel
    // discards playlist context on play_id. Encode a group membership reference
    // solely in collection rows. Raw search/current/queue IDs remain stable.
    fn context_id(group: &str, track: &str) -> String {
        format!("c:{group}:{track}")
    }
    fn context_selection(&self, id: &str) -> Option<(Vec<Track>, usize)> {
        let (group, track) = id.strip_prefix("c:")?.split_once(':')?;
        let valid_hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        if !matches!(group.as_bytes().first(), Some(b'a' | b'f' | b'r' | b'd'))
            || group.as_bytes().get(1) != Some(&b'-')
            || !valid_hash(group.get(2..)?)
            || !valid_hash(track)
        {
            return None;
        }
        let s = self.state.lock().unwrap();
        if group.starts_with("d-") {
            let (indices, at) = s.index.folder_tree(&s.cfg.root).context_queue(
                &s.index,
                group,
                track,
                QUEUE_LIMIT,
            )?;
            let tracks = indices
                .into_iter()
                .map(|i| s.index.tracks[i].clone())
                .collect();
            return Some((tracks, at));
        }
        let (_, _, tracks) = s.index.group(group, s.mode)?;
        let tracks: Vec<_> = tracks.into_iter().take(QUEUE_LIMIT).cloned().collect();
        let at = tracks.iter().position(|t| t.id == track)?;
        Some((tracks, at))
    }
    fn tracks_for(&self, args: &Value) -> Vec<Track> {
        let (index, mode, root) = {
            let s = self.state.lock().unwrap();
            (s.index.clone(), s.mode, s.cfg.root.clone())
        };
        if let Some(id) = args["id"].as_str().filter(|v| !v.is_empty()) {
            if id.starts_with("c:") {
                return self
                    .context_selection(id)
                    .map(|(q, at)| vec![q[at].clone()])
                    .unwrap_or_default();
            }
            if id.starts_with("d-") {
                return index
                    .folder_tree(&root)
                    .play_indices(id, QUEUE_LIMIT)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| index.tracks[i].clone())
                    .collect();
            }
            if let Some(t) = index.tracks.iter().find(|t| t.id == id) {
                return vec![t.clone()];
            }
            if let Some((_, _, ts)) = index.group(id, mode) {
                return ts.into_iter().take(QUEUE_LIMIT).cloned().collect();
            }
            return Vec::new();
        }
        let query = args["query"].as_str().unwrap_or("");
        if query.is_empty() || args["autoplay"] == true {
            return index.tracks.iter().take(QUEUE_LIMIT).cloned().collect();
        }
        index.search(query)
    }
    async fn music(&self, params: Value) -> Result<Value, String> {
        let args = &params["args"];
        let op = params["op"].as_str().unwrap_or("");
        match op {
            "state" => self.response(self.state()),
            "snapshot" => {
                let v = {
                    let s = self.state.lock().unwrap();
                    s.player.snapshot(&s.index)
                };
                self.response(v)
            }
            "library" => {
                if args["refresh"] == true {
                    let _ = self.scan_now();
                }
                let (idx, mode, root) = {
                    let s = self.state.lock().unwrap();
                    (s.index.clone(), s.mode, s.cfg.root.clone())
                };
                let mut playlists = Vec::<Value>::new();
                let mut albums = Vec::<Value>::new();
                let mut artists = Vec::<Value>::new();
                let mut thumbs = std::collections::BTreeMap::new();
                for (id, (title, author, ts)) in idx.groups(mode) {
                    let v = json!({"ID":id,"Title":title,"Author":author,"Count":ts.len().min(QUEUE_LIMIT)});
                    if !id.starts_with("r-") {
                        if let Some(c) = ts.iter().find_map(|t| idx.cover(t)) {
                            thumbs.insert(id.clone(), &c.thumb);
                        }
                    }
                    if id.starts_with("a-") {
                        albums.push(v)
                    } else if id.starts_with("r-") {
                        artists.push(v)
                    } else {
                        playlists.push(v)
                    }
                }
                for ls in [&mut playlists, &mut albums, &mut artists] {
                    ls.sort_by_key(|v| format!("{} {}", v["Author"], v["Title"]));
                    ls.truncate(2000);
                    // A provider reply must stay below 4 MiB even with large UTF-8 folder paths.
                    let mut size = 0usize;
                    ls.retain(|v| {
                        let n = v.to_string().len();
                        if size + n > 1_000_000 {
                            false
                        } else {
                            size += n;
                            true
                        }
                    });
                }
                // Keep all pre-existing rows and add thumbnails only within the
                // actual framed response budget, with margin for current state.
                let base = [&playlists, &albums, &artists]
                    .iter()
                    .map(|ls| ls.iter().map(|v| v.to_string().len() + 1).sum::<usize>())
                    .sum::<usize>();
                let mut budget = 3_800_000usize.saturating_sub(base);
                for ls in [&mut albums, &mut playlists] {
                    for v in ls {
                        if let Some(thumb) = v["ID"].as_str().and_then(|id| thumbs.get(id)) {
                            let cost = thumb.len() + 16;
                            if cost <= budget {
                                v["Thumb"] = json!(thumb);
                                budget -= cost;
                            }
                        }
                    }
                }
                self.response(json!({"liked":false,"liked_count":0,"sections":[],"playlists":playlists,"albums":albums,"artists":artists,"folder_tree":idx.folder_tree(&root).capability(),"status":self.status()}))
            }
            "playlist_items" => {
                let (idx, mode, root) = {
                    let s = self.state.lock().unwrap();
                    (s.index.clone(), s.mode, s.cfg.root.clone())
                };
                let id = args["id"].as_str().unwrap_or("");
                if id.starts_with("d-") {
                    let offset =
                        usize::try_from(args["offset"].as_u64().unwrap_or(0)).unwrap_or(usize::MAX);
                    let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 50) as usize;
                    return match idx.folder_tree(&root).page(&idx, id, offset, limit) {
                        Some(value) => self.response(value),
                        None => self.fail("Папка не найдена. Обновите медиатеку."),
                    };
                }
                if let Some((title, _, ts)) = idx.group(id, mode) {
                    let mut items = idx.track_list(ts.into_iter().take(QUEUE_LIMIT));
                    for row in &mut items {
                        if let Some(raw) = row["ID"].as_str().map(str::to_owned) {
                            row["ID"] = json!(Self::context_id(id, &raw));
                            row["RawID"] = json!(raw);
                        }
                    }
                    self.response(json!({"items":items,"tracks":items,"title":title}))
                } else {
                    self.response(json!({"items":[],"tracks":[]}))
                }
            }
            "search" => {
                let idx = self.state.lock().unwrap().index.clone();
                let tracks = idx.search(
                    args["query"]
                        .as_str()
                        .or_else(|| args["q"].as_str())
                        .unwrap_or(""),
                );
                let found = idx.track_list(tracks.iter());
                self.response(json!({"items":found,"tracks":found}))
            }
            "play" | "play_id" | "play_playlist" | "play_album" => {
                let tracks = self.tracks_for(args);
                let at = args["index"].as_u64().unwrap_or(0) as usize;
                if args["queue"] == true {
                    return self.enqueue(tracks);
                }
                if op == "play_id"
                    && let Some(id) = args["id"].as_str().filter(|id| id.starts_with("c:"))
                {
                    if let Some((tracks, at)) = self.context_selection(id) {
                        return self.start(tracks, at, 0.0).await;
                    }
                    return self.fail("Трек не найден в этой подборке. Обновите медиатеку.");
                }
                self.start(tracks, at, 0.0).await
            }
            "enqueue" => self.enqueue(self.tracks_for(args)),
            "pause" => self.pause_stop(true).await,
            "stop" => self.pause_stop(false).await,
            "resume" | "resume_saved" => {
                let (q, a, p, already) = {
                    let s = self.state.lock().unwrap();
                    let p = &s.player;
                    (p.queue.clone(), p.at, p.pos, p.playing)
                };
                if already {
                    self.response(Value::Null)
                } else {
                    self.start(q, a, p).await
                }
            }
            "next" | "prev" | "queue_play" => {
                let (q, a, repeat) = {
                    let s = self.state.lock().unwrap();
                    (s.player.queue.clone(), s.player.at, s.player.repeat.clone())
                };
                let index = if op == "next" {
                    if a + 1 < q.len() {
                        a + 1
                    } else if repeat == "all" {
                        0
                    } else {
                        return self.pause_stop(false).await;
                    }
                } else if op == "prev" {
                    a.saturating_sub(1)
                } else {
                    a.saturating_add(1)
                        .saturating_add(args["index"].as_u64().unwrap_or(0) as usize)
                };
                self.start(q, index, 0.0).await
            }
            "seek" => {
                let (q, a, p, d) = {
                    let s = self.state.lock().unwrap();
                    let p = &s.player;
                    (p.queue.clone(), p.at, p.pos, p.duration)
                };
                let delta = args["delta"].as_f64().unwrap_or(0.0);
                let target = if args["abs"] == true {
                    delta
                } else {
                    p + delta
                };
                let target = target
                    .max(0.0)
                    .min(if d > 0.0 { d.max(0.0) } else { 24.0 * 3600.0 });
                self.start(q, a, target).await
            }
            "repeat" => {
                let mode =
                    args["mode"]
                        .as_str()
                        .unwrap_or(if args["on"] == true { "one" } else { "off" });
                if !matches!(mode, "off" | "one" | "all") {
                    return self.fail("Неизвестный режим повтора");
                }
                {
                    self.state.lock().unwrap().player.repeat = mode.into();
                }
                self.response(Value::Null)
            }
            _ => self.fail("Операция пока не поддерживается"),
        }
    }
    fn enqueue(&self, tracks: Vec<Track>) -> Result<Value, String> {
        if tracks.is_empty() {
            return self.fail("Трек не найден");
        }
        {
            let mut s = self.state.lock().unwrap();
            let p = &mut s.player;
            let avail = QUEUE_LIMIT.saturating_sub(p.queue.len());
            p.queue.extend(tracks.into_iter().take(avail));
        }
        self.response(Value::Null)
    }
}
fn read_cache(data: &std::path::Path, cfg: &Settings) -> Option<Index> {
    cfg.valid().ok()?;
    let p = data.join("library.json");
    let meta = std::fs::metadata(&p).ok()?;
    if meta.len() > CACHE_LIMIT {
        return None;
    }
    let mut i: Index = serde_json::from_slice(&std::fs::read(p).ok()?).ok()?;
    let root_prefix = format!("{}/", cfg.root);
    if i.config_key != cfg.key()
        || i.tracks.len() > library::MAX_TRACKS
        || i.tracks.iter().any(|t| {
            !library::valid_relative(&t.path)
                || t.id != library::digest(&t.path)
                || (!cfg.root.is_empty() && !t.path.starts_with(&root_prefix))
        })
    {
        None
    } else {
        // Old 0.1.1 index has no covers. Reject malformed or out-of-scope
        // cached artwork independently; never discard valid track metadata.
        let mut remaining = cover::MAX_CACHE;
        i.covers.retain(|folder, c| {
            let size = c.bytes();
            let expected = if cfg.root.is_empty() {
                folder.clone()
            } else if folder.is_empty() {
                cfg.root.clone()
            } else {
                format!("{}/{}", cfg.root, folder)
            };
            let actual = c.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            if size > remaining || !c.valid() || actual != expected {
                return false;
            }
            remaining -= size;
            true
        });
        Some(i)
    }
}
fn save_cache(data: &std::path::Path, index: &Index) -> std::io::Result<bool> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut bytes = serde_json::to_vec(index)?;
    let mut artwork_saved = true;
    if bytes.len() as u64 > CACHE_LIMIT && !index.covers.is_empty() {
        let mut metadata = index.clone();
        metadata.covers.clear();
        bytes = serde_json::to_vec(&metadata)?;
        artwork_saved = false;
    }
    if bytes.len() as u64 > CACHE_LIMIT {
        return Err(std::io::Error::other("cache limit"));
    }
    let path = data.join("library.json");
    let tmp = data.join("library.json.write");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let saved = f.write_all(&bytes)
        .and_then(|_| f.sync_all())
        .and_then(|_| std::fs::rename(&tmp, path));
    if let Err(error) = saved {
        let _ = std::fs::remove_file(tmp);
        return Err(error);
    }
    Ok(artwork_saved)
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn synthetic_cache_roundtrip_and_failed_publish() {
        let data = std::env::temp_dir().join(format!("smb-cache-{}", std::process::id()));
        fs::create_dir(&data).unwrap();
        let values = json!({"server":"synthetic.invalid", "share":"demo", "root":"Music",
            "username":"fixture", "password":"synthetic-only"});
        let settings = Settings::from(values.as_object().unwrap());
        let mut index = Index::default();
        index.config_key = settings.key();
        let path = data.join("library.json");
        fs::create_dir(&path).unwrap();
        assert!(save_cache(&data, &index).is_err());
        assert!(!data.join("library.json.write").exists());
        fs::remove_dir(&path).unwrap();
        assert!(save_cache(&data, &index).unwrap());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!fs::read_to_string(&path).unwrap().contains("synthetic-only"));
        assert_eq!(read_cache(&data, &settings).unwrap().config_key, index.config_key);
        fs::remove_dir_all(data).unwrap();
    }
}
impl Plugin for App {
    fn request(&self, method: &str, params: Value) -> Response<'_> {
        let method = method.to_owned();
        Box::pin(async move {
            match method.as_str() {
                "music" => self.music(params).await,
                "volume" | "music.volume" => {
                    let v = params["v"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
                    self.gain.store(v.to_bits(), Ordering::Relaxed);
                    Ok(Value::Null)
                }
                "panel.action" => match params["action"].as_str().unwrap_or("") {
                    "scan" => Ok(json!({"message":self.scan_now()?})),
                    "status" => Ok(json!({"message":self.status()})),
                    "cancel" => {
                        let mut s = self.state.lock().unwrap();
                        if let Some(c) = s.scan_cancel.take() {
                            c.store(true, Ordering::Release)
                        }
                        s.scan_progress = None;
                        s.scan_status = "Сканирование отменено".into();
                        Ok(json!({"message":"Сканирование отменено"}))
                    }
                    "test" => {
                        let cfg = self.state.lock().unwrap().cfg.clone();
                        let con = Connection::open(&cfg).await?;
                        con.close().await;
                        Ok(
                            json!({"message":"Подключение к SMB2/3 успешно. Запустите сканирование."}),
                        )
                    }
                    _ => Err("Неизвестное действие".into()),
                },
                _ => Ok(Value::Null),
            }
        })
    }
    fn configure(&self, settings: Map<String, Value>) {
        let new = Settings::from(&settings);
        let mut s = self.state.lock().unwrap();
        // Display-only choice: never invalidate the cache, cancel scans, stop
        // playback or alter the connection identity for a grouping switch.
        s.mode = Mode::from_setting(settings.get("grouping_mode").and_then(Value::as_str));
        if s.cfg != new {
            if let Some(c) = s.scan_cancel.take() {
                c.store(true, Ordering::Release)
            }
            if let Some(c) = s.play_cancel.take() {
                c.store(true, Ordering::Release)
            }
            s.revision = s.revision.wrapping_add(1);
            s.player.generation = s.player.generation.wrapping_add(1);
            let generation = s.player.generation;
            s.player = Player {
                generation,
                repeat: "off".into(),
                ..Default::default()
            };
            s.index = Arc::new(Index::default());
            s.cfg = new;
            s.scan_progress = None;
            s.scan_status = "Настройки обновлены. Нажмите сканирование.".into();
            let _ = std::fs::remove_file(self.data.join("library.json"));
        }
    }
    fn stop(&self) {
        let mut s = self.state.lock().unwrap();
        if let Some(c) = s.scan_cancel.take() {
            c.store(true, Ordering::Release)
        }
        if let Some(c) = s.play_cancel.take() {
            c.store(true, Ordering::Release)
        }
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    process::serve_rpc(|init, host| Ok(Box::new(App::new(init, host)))).await
}
