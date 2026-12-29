// SPDX-License-Identifier: MIT
// Derived browse grouping. The audio index (paths, IDs and original tags) is
// immutable; this view is rebuilt in memory once per index, never on disk.
use crate::library::{Track, digest, disc_parent};
use caseless::Caseless;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use unicode_normalization::UnicodeNormalization;
use unicode_script::{Script, UnicodeScript};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Tags,
    Folders,
}
impl Mode {
    pub fn from_setting(raw: Option<&str>) -> Self {
        if matches!(raw, Some("По папкам" | "folders")) {
            Self::Folders
        } else {
            Self::Tags
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Tags => "по тегам (с алиасами)",
            Self::Folders => "по папкам",
        }
    }
    pub fn other(self) -> Self {
        match self {
            Self::Tags => Self::Folders,
            Self::Folders => Self::Tags,
        }
    }
}
pub fn key(value: &str) -> String {
    // Normalize width/compatibility, full Unicode casefold (ß/SS, sigma etc.),
    // recompose and remove differences in runs of Unicode whitespace.
    value
        .nfkc()
        .default_case_fold()
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
fn physical_order(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (ak, bk) = (key(a), key(b));
    let (x, y) = (ak.as_bytes(), bk.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            let (mut ei, mut ej) = (i, j);
            while ei < x.len() && x[ei].is_ascii_digit() {
                ei += 1;
            }
            while ej < y.len() && y[ej].is_ascii_digit() {
                ej += 1;
            }
            let aa = &x[i..ei];
            let bb = &y[j..ej];
            let da = aa
                .iter()
                .position(|c| *c != b'0')
                .map_or(&aa[aa.len()..], |n| &aa[n..]);
            let db = bb
                .iter()
                .position(|c| *c != b'0')
                .map_or(&bb[bb.len()..], |n| &bb[n..]);
            let order = da
                .len()
                .cmp(&db.len())
                .then_with(|| da.cmp(db))
                .then_with(|| aa.len().cmp(&bb.len()));
            if order != Ordering::Equal {
                return order;
            }
            i = ei;
            j = ej;
        } else {
            let order = x[i].cmp(&y[j]);
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    x.len()
        .saturating_sub(i)
        .cmp(&y.len().saturating_sub(j))
        .then_with(|| a.cmp(b))
}
fn album_artist(t: &Track) -> &str {
    if t.album_artist.trim().is_empty() {
        &t.artist
    } else {
        &t.album_artist
    }
}
fn album_dir(t: &Track) -> &str {
    disc_parent(&t.folder).unwrap_or(&t.folder)
}
fn scope(dir: &str) -> (&str, &str) {
    // Full physical artist root, not just its name. Distinct directories
    // are not collapsed by normalization (even on case-sensitive NAS).
    let parent = dir.rsplit_once('/').map_or("", |(parent, _)| parent);
    (parent, parent.rsplit('/').next().unwrap_or(""))
}
fn generic(name: &str) -> bool {
    matches!(
        key(name).as_str(),
        "" | "various artists"
            | "various"
            | "va"
            | "v.a."
            | "compilation"
            | "compilations"
            | "soundtrack"
            | "soundtracks"
            | "ost"
            | "unknown artist"
            | "неизвестный исполнитель"
            | "разные исполнители"
            | "сборник"
            | "сборники"
            | "music"
            | "albums"
            | "album"
            | "artists"
            | "lossless"
            | "flac"
            | "mp3"
            | "misc"
            | "other"
            | "разное"
            | "музыка"
            | "альбомы"
            | "исполнители"
    )
}
fn scripts(value: &str) -> HashSet<Script> {
    value
        .chars()
        .filter(|c| c.is_alphabetic())
        .map(|c| c.script())
        .filter(|s| !matches!(s, Script::Common | Script::Inherited | Script::Unknown))
        .collect()
}
fn different_scripts(a: &str, b: &str) -> bool {
    let (a, b) = (scripts(a), scripts(b));
    !a.is_empty() && !b.is_empty() && a.is_disjoint(&b)
}

#[derive(Default)]
struct Evidence {
    // Homogeneous artist/album-artist albums only; one vote per directory.
    by_artist: BTreeMap<String, (String, BTreeSet<String>)>,
}
struct Alias {
    key: String,
    original: String,
    albums: BTreeSet<String>,
}

// Album folders containing compilation/guest tracks never vote for aliases.
// A cross-script match is deliberately conservative, not transliteration:
// anchor folder label in one homogeneous album and exactly one alternate
// artist label established across two+ homogeneous albums in that root.
fn aliases(
    tracks: &[Track],
    dirs: &BTreeMap<String, Vec<usize>>,
    norm: &[Norm],
) -> BTreeMap<String, Alias> {
    let mut evidence = BTreeMap::<String, Evidence>::new();
    for (dir, indices) in dirs {
        let (root, name) = scope(dir);
        if root.is_empty() || generic(name) || indices.len() < 2 {
            continue;
        }
        let first = indices[0];
        let k = &norm[first].album_artist;
        if k.is_empty()
            || generic(album_artist(&tracks[first]))
            || !indices
                .iter()
                .all(|&i| tracks[i].tagged && norm[i].artist == *k && norm[i].album_artist == *k)
        {
            continue;
        }
        let entry = evidence
            .entry(root.to_owned())
            .or_default()
            .by_artist
            .entry(k.clone())
            .or_insert_with(|| (album_artist(&tracks[first]).to_owned(), BTreeSet::new()));
        entry.1.insert(dir.clone());
    }
    let mut result = BTreeMap::new();
    for (root, mut e) in evidence {
        let name = root.rsplit('/').next().unwrap_or("");
        let anchor = key(name);
        if e.by_artist.remove(&anchor).is_none() || e.by_artist.len() != 1 {
            continue;
        }
        let (alt, (original, albums)) = e.by_artist.into_iter().next().unwrap();
        if albums.len() >= 2 && different_scripts(name, &original) {
            result.insert(
                root,
                Alias {
                    key: alt,
                    original,
                    albums,
                },
            );
        }
    }
    result
}
struct Norm {
    artist: String,
    album_artist: String,
    album: String,
}
struct Chosen {
    key: String,
    display: String,
    alias: Option<String>,
}
fn choose(
    raw: &str,
    norm: &str,
    dir: &str,
    root: &str,
    folder_name: &str,
    aliases: &BTreeMap<String, Alias>,
) -> Chosen {
    let folder_key = key(folder_name);
    let same = !root.is_empty() && !generic(folder_name) && norm == folder_key;
    let alias = aliases.get(root);
    let confirmed = alias.is_some_and(|a| norm == a.key && a.albums.contains(dir));
    if same || confirmed {
        Chosen {
            key: folder_key,
            display: folder_name.to_owned(),
            alias: alias.map(|a| a.original.clone()),
        }
    } else {
        Chosen {
            key: norm.to_owned(),
            display: raw.to_owned(),
            alias: None,
        }
    }
}
fn shown_artist(c: &Chosen) -> String {
    match &c.alias {
        Some(alt) => format!("{} · {}", c.display, alt),
        None => c.display.clone(),
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub title: String,
    pub author: String,
    pub indices: Vec<usize>,
}
#[derive(Default)]
pub struct Plan {
    pub groups: BTreeMap<String, Group>,
    pub search_aliases: Vec<Option<String>>,
}
impl Plan {
    /// Physical Artist/Album[/CD] presentation. Tags never participate in
    /// membership or display labels for these collections. Distinct directory
    /// paths stay distinct even if their visible names coincide.
    pub fn build_folders(tracks: &[Track]) -> Self {
        let mut albums = BTreeMap::<String, Group>::new();
        let mut artists = BTreeMap::<String, Group>::new();
        let mut folders = BTreeMap::<&str, Vec<usize>>::new();
        for (i, t) in tracks.iter().enumerate() {
            let dir = album_dir(t);
            let (root, name) = scope(dir);
            let album = if dir.is_empty() {
                "Корневая папка"
            } else {
                dir.rsplit('/').next().unwrap_or(dir)
            };
            let artist = if root.is_empty() {
                "Без папки исполнителя"
            } else {
                name
            };
            albums
                .entry(dir.to_owned())
                .or_insert_with(|| Group {
                    title: album.to_owned(),
                    author: if root.is_empty() {
                        artist.to_owned()
                    } else {
                        root.to_owned()
                    },
                    indices: Vec::new(),
                })
                .indices
                .push(i);
            // Preserve full parent path as identity. Display the relative
            // parent path for nested collections so same-name roots can be told apart.
            artists
                .entry(root.to_owned())
                .or_insert_with(|| Group {
                    title: artist.to_owned(),
                    author: if root.is_empty() {
                        "Файлы без уровня исполнителя".into()
                    } else if root.contains('/') {
                        root.to_owned()
                    } else {
                        "Папка исполнителя".into()
                    },
                    indices: Vec::new(),
                })
                .indices
                .push(i);
            folders.entry(&t.folder).or_default().push(i);
        }
        let mut groups = BTreeMap::new();
        for (dir, mut g) in albums {
            g.indices
                .sort_by(|&a, &b| physical_order(&tracks[a].path, &tracks[b].path));
            groups.insert(
                format!("a-{}", digest(&format!("folder-album-v1\0{dir}"))),
                g,
            );
        }
        for (folder, indices) in folders {
            groups.insert(
                format!("f-{}", digest(folder)),
                Group {
                    title: if folder.is_empty() {
                        "Корневая папка".into()
                    } else {
                        folder.into()
                    },
                    author: "Папка".into(),
                    indices,
                },
            );
        }
        for (root, mut g) in artists {
            g.indices
                .sort_by(|&a, &b| physical_order(&tracks[a].path, &tracks[b].path));
            groups.insert(
                format!("r-{}", digest(&format!("folder-artist-v1\0{root}"))),
                g,
            );
        }
        Self {
            groups,
            search_aliases: vec![None; tracks.len()],
        }
    }
    pub fn build(tracks: &[Track]) -> Self {
        let norm: Vec<_> = tracks
            .iter()
            .map(|t| Norm {
                artist: key(&t.artist),
                album_artist: key(album_artist(t)),
                album: key(&t.album),
            })
            .collect();
        let mut dirs = BTreeMap::<String, Vec<usize>>::new();
        // Raw old counts permit keeping exactly the old group ID whenever its
        // membership has not changed. A split/merge gets a deterministic ID.
        let mut old_albums = BTreeMap::<(&str, &str), usize>::new();
        let mut old_artists = BTreeMap::<&str, usize>::new();
        let mut folders = BTreeMap::<&str, Vec<usize>>::new();
        for (i, t) in tracks.iter().enumerate() {
            dirs.entry(album_dir(t).to_owned()).or_default().push(i);
            *old_albums.entry((album_artist(t), &t.album)).or_default() += 1;
            *old_artists.entry(&t.artist).or_default() += 1;
            folders.entry(&t.folder).or_default().push(i);
        }
        let aliases = aliases(tracks, &dirs, &norm);
        let mut search_aliases = Vec::with_capacity(tracks.len());
        let mut albums = BTreeMap::<(String, String, String), Group>::new();
        let mut artists = BTreeMap::<(String, String), Group>::new();
        for (i, t) in tracks.iter().enumerate() {
            let dir = album_dir(t);
            let (root, name) = scope(dir);
            let a = choose(
                album_artist(t),
                &norm[i].album_artist,
                dir,
                root,
                name,
                &aliases,
            );
            let p = choose(&t.artist, &norm[i].artist, dir, root, name, &aliases);
            search_aliases.push(p.alias.as_deref().map(key));
            let album = albums
                .entry((dir.to_owned(), a.key.clone(), norm[i].album.clone()))
                .or_insert_with(|| Group {
                    title: t.album.clone(),
                    author: shown_artist(&a),
                    indices: Vec::new(),
                });
            album.indices.push(i);
            let artist = artists
                .entry((root.to_owned(), p.key.clone()))
                .or_insert_with(|| Group {
                    title: p.display.clone(),
                    author: p.alias.clone().unwrap_or_else(|| "Исполнитель".into()),
                    indices: Vec::new(),
                });
            artist.indices.push(i);
        }
        let mut groups = BTreeMap::new();
        for ((dir, artist, title), mut g) in albums {
            let first = &tracks[g.indices[0]];
            let raw = (album_artist(first), first.album.as_str());
            let unchanged = old_albums.get(&raw) == Some(&g.indices.len())
                && g.indices
                    .iter()
                    .all(|&i| (album_artist(&tracks[i]), tracks[i].album.as_str()) == raw);
            let id = if unchanged {
                format!("a-{}", digest(&format!("{}\0{}", raw.0, raw.1)))
            } else {
                format!(
                    "a-{}",
                    digest(&format!("album-v2\0{dir}\0{artist}\0{title}"))
                )
            };
            g.indices.sort_by_key(|&i| {
                let t = &tracks[i];
                (t.disc, t.track, key(&t.title), &t.path)
            });
            groups.insert(id, g);
        }
        for (folder, indices) in folders {
            groups.insert(
                format!("f-{}", digest(folder)),
                Group {
                    title: if folder.is_empty() {
                        "Корневая папка".into()
                    } else {
                        folder.into()
                    },
                    author: "Папка".into(),
                    indices,
                },
            );
        }
        for ((root, artist), g) in artists {
            let raw = tracks[g.indices[0]].artist.as_str();
            let unchanged = old_artists.get(raw) == Some(&g.indices.len())
                && g.indices.iter().all(|&i| tracks[i].artist == raw);
            let id = if unchanged {
                format!("r-{}", digest(raw))
            } else {
                format!("r-{}", digest(&format!("artist-v2\0{root}\0{artist}")))
            };
            groups.insert(id, g);
        }
        Self {
            groups,
            search_aliases,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn track(folder: &str, artist: &str, album_artist: &str, title: &str, i: u32) -> Track {
        let path = format!("{folder}/{i:02}.flac");
        Track {
            id: digest(&path),
            path,
            folder: folder.into(),
            title: format!("Track {i}"),
            artist: artist.into(),
            album: title.into(),
            album_artist: album_artist.into(),
            genre: String::new(),
            year: 2026,
            track: i,
            disc: 0,
            len: 100,
            written: 0,
            duration: 1.0,
            tagged: true,
        }
    }
    fn of<'a>(plan: &'a Plan, prefix: &str) -> Vec<(&'a String, &'a Group)> {
        plan.groups
            .iter()
            .filter(|(id, _)| id.starts_with(prefix))
            .collect()
    }
    #[test]
    fn folders_mode_ignores_guest_and_album_tags_preserves_physical_members() {
        let mut tracks = Vec::new();
        for n in 1..=40 {
            tracks.push(track(
                if n <= 20 {
                    "Guest Band/Live/CD 1"
                } else {
                    "Guest Band/Live/CD 2"
                },
                &format!("Guest Band feat {n}"),
                &format!("Different tag {n}"),
                "Wrong album title",
                n,
            ));
        }
        tracks.push(track(
            "Various Artists/Compilation",
            "A",
            "Various Artists",
            "Tagged A",
            1,
        ));
        tracks.push(track(
            "Various Artists/Compilation",
            "B",
            "Various Artists",
            "Tagged B",
            2,
        ));
        tracks.push(track(
            "Root A/Same/Best",
            "Different",
            "Different",
            "Different",
            1,
        ));
        tracks.push(track(
            "Root B/Same/Best",
            "Different",
            "Different",
            "Different",
            1,
        ));
        tracks.push(track("Flat Album", "A", "A", "Wrong", 1));
        let raw = tracks.clone();
        let p = Plan::build_folders(&tracks);
        let albums = of(&p, "a-");
        let artists = of(&p, "r-");
        let live = albums.iter().find(|(_, g)| g.title == "Live").unwrap().1;
        assert_eq!(
            (live.author.as_str(), live.indices.len()),
            ("Guest Band", 40)
        );
        let guest = artists
            .iter()
            .find(|(_, g)| g.title == "Guest Band")
            .unwrap()
            .1;
        assert_eq!(guest.indices.len(), 40);
        let va = albums
            .iter()
            .find(|(_, g)| g.title == "Compilation")
            .unwrap()
            .1;
        assert_eq!(
            (va.author.as_str(), va.indices.len()),
            ("Various Artists", 2)
        );
        assert_eq!(albums.iter().filter(|(_, g)| g.title == "Best").count(), 2);
        assert_eq!(artists.iter().filter(|(_, g)| g.title == "Same").count(), 2);
        assert!(
            artists
                .iter()
                .any(|(_, g)| g.title == "Без папки исполнителя")
        );
        assert_eq!(tracks, raw);
        assert!(physical_order("CD 2/02.flac", "CD 10/01.flac").is_lt());
    }
    #[test]
    fn unicode_full_caseless_keys() {
        assert_eq!(key("ＡＮＲＩ"), key("Anri"));
        assert_eq!(key("Straße"), key("STRASSE"));
        assert_eq!(key("A\u{30a}"), key("Å"));
        assert_eq!(key("ΟΣ"), key("ος"));
        assert_eq!(key("  A  B "), key("a b"));
        assert!(!different_scripts("Beyoncé", "Other"));
        assert!(different_scripts("Anri", "杏里"));
    }
    #[test]
    fn anri_eight_releases_82_tracks_raw_tags_and_ids_intact() {
        let mut tracks = Vec::new();
        for (album, (tag, count)) in [
            ("Anri", 11),
            ("ANRI", 10),
            ("杏里", 10),
            ("杏里", 10),
            ("杏里", 10),
            ("杏里", 10),
            ("杏里", 10),
            ("杏里", 11),
        ]
        .into_iter()
        .enumerate()
        {
            let folder = format!("Anri/Album {album}");
            for i in 1..=count {
                let location = if album == 7 && i > 5 {
                    format!("{folder}/CD 2")
                } else {
                    folder.clone()
                };
                tracks.push(track(&location, tag, tag, &format!("Album {album}"), i));
            }
        }
        let raw = tracks.clone();
        let p = Plan::build(&tracks);
        let albums = of(&p, "a-");
        let artists = of(&p, "r-");
        assert_eq!(albums.len(), 8);
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].1.title, "Anri");
        assert_eq!(artists[0].1.author, "杏里");
        assert_eq!(artists[0].1.indices.len(), 82);
        let mut members = Vec::new();
        for (id, g) in albums {
            assert_eq!(g.author, "Anri · 杏里");
            let first = &tracks[g.indices[0]];
            assert_eq!(
                id,
                &format!(
                    "a-{}",
                    digest(&format!("{}\0{}", first.album_artist, first.album))
                )
            );
            assert!(g.indices.iter().all(|&i| tracks[i].album == g.title));
            members.extend(g.indices.iter().copied());
        }
        members.sort_unstable();
        assert_eq!(members, (0..82).collect::<Vec<_>>());
        assert_eq!(tracks, raw);
        assert!(
            p.search_aliases
                .iter()
                .all(|a| a.as_deref() == Some("杏里"))
        );
        let other = Plan::build(&tracks);
        assert_eq!(
            p.groups.keys().collect::<Vec<_>>(),
            other.groups.keys().collect::<Vec<_>>()
        );
    }
    #[test]
    fn no_cross_root_or_compilation_merges() {
        let tracks = vec![
            track("Root1/Same/Best", "Same", "Same", "Best", 1),
            track("Root2/Same/Best", "SAME", "SAME", "Best", 1),
            track(
                "Various Artists/Compilation",
                "Singer A",
                "Various Artists",
                "Compilation",
                1,
            ),
            track(
                "Various Artists/Compilation",
                "Singer B",
                "Various Artists",
                "Compilation",
                2,
            ),
        ];
        let p = Plan::build(&tracks);
        let a = of(&p, "a-");
        let r = of(&p, "r-");
        assert_eq!(a.len(), 3);
        assert_eq!(r.len(), 4);
        assert_eq!(a.iter().filter(|(_, g)| g.title == "Best").count(), 2);
        assert_eq!(r.iter().filter(|(_, g)| key(&g.title) == "same").count(), 2);
        let compilation = a.iter().find(|(_, g)| g.title == "Compilation").unwrap().1;
        assert_eq!(
            (compilation.author.as_str(), compilation.indices.len()),
            ("Various Artists", 2)
        );
        for (_, g) in r {
            assert_eq!(g.indices.len(), 1);
        }
        assert!(p.search_aliases.iter().all(Option::is_none));
    }
    #[test]
    fn no_unanchored_ambiguous_or_same_script_aliases() {
        fn release(tracks: &mut Vec<Track>, root: &str, album: &str, artist: &str) {
            for i in 1..=2 {
                tracks.push(track(&format!("{root}/{album}"), artist, artist, album, i));
            }
        }
        let mut tracks = Vec::new();
        // Alternate artist in same Latin script must not be renamed.
        release(&mut tracks, "Anri", "A", "Anri");
        release(&mut tracks, "Anri", "B", "Other");
        release(&mut tracks, "Anri", "C", "Other");
        // No anchor, even two homogeneous Japanese releases.
        release(&mut tracks, "OtherRoot/Anri", "D", "杏里");
        release(&mut tracks, "OtherRoot/Anri", "E", "杏里");
        // Only one foreign album has insufficient cross-script evidence.
        release(&mut tracks, "Third/Anri", "F", "Anri");
        release(&mut tracks, "Third/Anri", "G", "杏里");
        // Ambiguous two foreign labels in a root must not collide.
        release(&mut tracks, "Fourth/Anri", "H", "Anri");
        release(&mut tracks, "Fourth/Anri", "I", "杏里");
        release(&mut tracks, "Fourth/Anri", "J", "杏里");
        release(&mut tracks, "Fourth/Anri", "K", "別人");
        release(&mut tracks, "Fourth/Anri", "L", "別人");
        let p = Plan::build(&tracks);
        assert!(p.search_aliases.iter().all(Option::is_none));
        assert_eq!(of(&p, "r-").len(), 8);
    }
    #[test]
    fn case_only_normalization_and_flat_layout() {
        let tracks = vec![
            track("Artist/Release", "ARTIST", "ARTIST", "RELEASE", 1),
            track("Artist/Release", "Artist", "Artist", "Release", 2),
            track("Flat Release", "Unknown", "Unknown", "Flat Release", 1),
            track("Another flat", "UNKNOWN", "UNKNOWN", "Different", 1),
        ];
        let p = Plan::build(&tracks);
        assert_eq!(of(&p, "a-").len(), 3);
        assert_eq!(of(&p, "r-").len(), 2);
        assert_eq!(
            of(&p, "a-")
                .iter()
                .find(|(_, g)| key(&g.title) == "release")
                .unwrap()
                .1
                .indices
                .len(),
            2
        );
        assert_eq!(
            of(&p, "r-")
                .iter()
                .find(|(_, g)| key(&g.title) == "artist")
                .unwrap()
                .1
                .indices
                .len(),
            2
        );
        assert!(p.search_aliases.iter().all(Option::is_none));
    }
}
