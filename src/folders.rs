// SPDX-License-Identifier: MIT
// Read-only tree derived from validated cached paths; no SMB requests here.
// Traversal IDs are opaque and are resolved solely against this index.
use crate::grouping::key;
use crate::library::{Index, digest};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn folder_id(path: &str) -> String {
    format!("d-{}", digest(path))
}
fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}
fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}
fn actual_relative<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    if root.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(root)?.strip_prefix('/')
    }
}

#[derive(Default)]
struct Node {
    path: String,
    children: Vec<String>,
    direct: Vec<usize>,
    count: usize,
    cover: Option<usize>,
}
impl Node {
    fn title(&self) -> &str {
        if self.path.is_empty() {
            "Папки"
        } else {
            leaf(&self.path)
        }
    }
    fn summary(&self) -> Value {
        json!({"ID":folder_id(&self.path),"Title":self.title(),"Count":self.count})
    }
}
#[derive(Default)]
pub struct Tree {
    nodes: BTreeMap<String, Node>,
}
impl Tree {
    pub fn build(index: &Index, root: &str) -> Self {
        let mut paths = BTreeMap::<String, Node>::new();
        let mut edges = BTreeSet::<(String, String)>::new();
        paths.insert(String::new(), Node::default());
        for (i, t) in index.tracks.iter().enumerate() {
            let Some(rel) =
                actual_relative(&t.path, root).filter(|p| crate::library::valid_relative(p))
            else {
                continue;
            };
            let dir = parent(rel);
            let mut cursor = dir;
            let with_cover = index.cover(t).is_some();
            loop {
                let node = paths.entry(cursor.to_owned()).or_insert_with(|| Node {
                    path: cursor.to_owned(),
                    ..Default::default()
                });
                node.count += 1;
                if cursor == dir {
                    node.direct.push(i);
                }
                if with_cover && node.cover.is_none() {
                    node.cover = Some(i);
                }
                if cursor.is_empty() {
                    break;
                }
                let up = parent(cursor);
                edges.insert((up.to_owned(), cursor.to_owned()));
                cursor = up;
            }
        }
        for (up, child) in edges {
            // Only indexed ancestors exist; no empty/non-audio folders.
            if let Some(node) = paths.get_mut(&up) {
                node.children.push(folder_id(&child));
            }
        }
        let mut nodes: BTreeMap<_, _> =
            paths.into_iter().map(|(p, n)| (folder_id(&p), n)).collect();
        let sort_keys: BTreeMap<_, _> = nodes
            .iter()
            .map(|(id, n)| (id.clone(), (key(n.title()), n.path.clone())))
            .collect();
        for n in nodes.values_mut() {
            n.children.sort_by(|a, b| {
                natural(&sort_keys[a].0, &sort_keys[b].0)
                    .then_with(|| sort_keys[a].1.cmp(&sort_keys[b].1))
            });
            n.direct.sort_by(|&a, &b| {
                natural(
                    &key(leaf(&index.tracks[a].path)),
                    &key(leaf(&index.tracks[b].path)),
                )
                .then_with(|| index.tracks[a].path.cmp(&index.tracks[b].path))
            });
        }
        Self { nodes }
    }
    pub fn capability(&self) -> Value {
        let root = &self.nodes[&folder_id("")];
        json!({"version":1,"root":root.summary()})
    }
    pub fn page(&self, index: &Index, id: &str, offset: usize, limit: usize) -> Option<Value> {
        let node = self.nodes.get(id)?;
        let total = node.children.len() + node.direct.len();
        let limit = limit.clamp(1, 50);
        let begin = offset.min(total);
        let end = begin.saturating_add(limit).min(total);
        let mut folders = Vec::new();
        let mut tracks = Vec::new();
        for i in begin..end {
            if let Some(child) = node.children.get(i).and_then(|id| self.nodes.get(id)) {
                let mut row = child.summary();
                if let Some(c) = child.cover.and_then(|i| index.cover(&index.tracks[i])) {
                    row["Thumb"] = json!(&c.thumb);
                }
                folders.push(row);
            } else if let Some(&j) = node.direct.get(i.saturating_sub(node.children.len())) {
                let t = &index.tracks[j];
                let mut row = index.track_ui(t, false);
                // The native panel sends only this opaque ID on a click. Carry
                // parent folder context, but never change the raw track identity.
                row["ID"] = json!(format!("c:{id}:{}", t.id));
                row["RawID"] = json!(&t.id);
                row["FileName"] = json!(leaf(&t.path));
                tracks.push(row);
            }
        }
        let mut breadcrumbs = Vec::new();
        let mut p = node.path.as_str();
        loop {
            breadcrumbs.push(self.nodes.get(&folder_id(p))?.summary());
            if p.is_empty() {
                break;
            }
            p = parent(p);
        }
        breadcrumbs.reverse();
        Some(
            json!({"folder":node.summary(),"breadcrumbs":breadcrumbs,"folders":folders,"tracks":tracks,"items":tracks,
                    "offset":begin,"next_offset":if end<total{Some(end)}else{None},"total":total,"direct_count":node.direct.len()}),
        )
    }
    /// Choose a direct row of this folder and play the same recursively ordered
    /// subtree as explicit folder play, starting at that row. Long folders are
    /// paginated, so a clicked row must remain playable even beyond 250 tracks.
    /// Reject forged/stale membership; only direct rows were displayed by page().
    pub fn context_queue(
        &self,
        index: &Index,
        id: &str,
        raw: &str,
        limit: usize,
    ) -> Option<(Vec<usize>, usize)> {
        if limit == 0 {
            return None;
        }
        let node = self.nodes.get(id)?;
        if !node.direct.iter().any(|&i| index.tracks[i].id == raw) {
            return None;
        }
        // Bounded by MAX_TRACKS in the validated index, not by external input.
        let all = self.play_indices(id, index.tracks.len())?;
        let at = all.iter().position(|&i| index.tracks[i].id == raw)?;
        if all.len() <= limit {
            Some((all, at))
        } else {
            // The queue cap is unchanged; in a long folder, preserve selected
            // row + following rows rather than silently rejecting late pages.
            Some((all.into_iter().skip(at).take(limit).collect(), 0))
        }
    }
    pub fn play_indices(&self, id: &str, limit: usize) -> Option<Vec<usize>> {
        let mut stack = vec![id.to_owned()];
        let mut result = Vec::new();
        while let Some(id) = stack.pop() {
            let node = self.nodes.get(&id)?;
            let remain = limit.saturating_sub(result.len());
            if remain == 0 {
                break;
            }
            result.extend(node.direct.iter().take(remain).copied());
            stack.extend(node.children.iter().rev().cloned());
        }
        Some(result)
    }
}

// Natural order for numbered folders/files; Unicode normalized text is
// compared by character bytes, digit runs by magnitude without integer overflow.
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (mut ei, mut ej) = (i, j);
            while ei < a.len() && a[ei].is_ascii_digit() {
                ei += 1;
            }
            while ej < b.len() && b[ej].is_ascii_digit() {
                ej += 1;
            }
            let aa = &a[i..ei];
            let bb = &b[j..ej];
            let da = aa
                .iter()
                .position(|c| *c != b'0')
                .map_or(&aa[aa.len()..], |x| &aa[x..]);
            let db = bb
                .iter()
                .position(|c| *c != b'0')
                .map_or(&bb[bb.len()..], |x| &bb[x..]);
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
            let order = a[i].cmp(&b[j]);
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    a.len().saturating_sub(i).cmp(&b.len().saturating_sub(j))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_subtree_and_limit() {
        let mut index = Index::default();
        for n in 1..=270 {
            let folder = if n <= 260 {
                "Artist/Album/CD 2"
            } else {
                "Artist/Album/CD 10"
            };
            let path = format!("Collection/{folder}/{n}.flac");
            index.tracks.push(crate::library::Track {
                id: digest(&path),
                path,
                folder: folder.into(),
                title: format!("Track {n}"),
                artist: "Raw".into(),
                album: "Raw album".into(),
                album_artist: "Raw".into(),
                genre: String::new(),
                year: 0,
                track: n,
                disc: 0,
                len: 10,
                written: 0,
                duration: 1.0,
                tagged: true,
            });
        }
        let tree = Tree::build(&index, "Collection");
        let root = tree.capability()["root"]["ID"].as_str().unwrap().to_owned();
        assert_eq!(tree.play_indices(&root, 250).unwrap().len(), 250);
        let all = tree.play_indices(&root, 300).unwrap();
        assert_eq!(all.len(), 270);
        assert_eq!(all.iter().copied().collect::<BTreeSet<_>>().len(), 270);
        assert!(tree.play_indices("d-unknown", 250).is_none());
        let artist = tree.page(&index, &root, 0, 50).unwrap()["folders"][0]["ID"]
            .as_str()
            .unwrap()
            .to_owned();
        let album = tree.page(&index, &artist, 0, 50).unwrap()["folders"][0]["ID"]
            .as_str()
            .unwrap()
            .to_owned();
        let page = tree.page(&index, &album, 0, 50).unwrap();
        assert_eq!(page["folders"][0]["Title"], "CD 2");
        assert_eq!(page["folders"][1]["Title"], "CD 10");
        let cd = page["folders"][0]["ID"].as_str().unwrap();
        let p = tree.page(&index, cd, 0, 100).unwrap();
        assert_eq!(p["tracks"].as_array().unwrap().len(), 50);
        assert_eq!(p["next_offset"], 50);
        let first = &p["tracks"][0];
        let raw = first["RawID"].as_str().unwrap();
        assert_eq!(first["ID"], format!("c:{cd}:{raw}"));
        let (queue, at) = tree.context_queue(&index, cd, raw, 250).unwrap();
        assert_eq!(at, 0);
        assert_eq!(queue.len(), 250);
        assert_eq!(index.tracks[queue[0]].id, raw);
        let late = tree.page(&index, cd, 250, 50).unwrap();
        let raw_late = late["tracks"][5]["RawID"].as_str().unwrap();
        let (queue, at) = tree.context_queue(&index, cd, raw_late, 250).unwrap();
        assert_eq!(at, 0);
        assert_eq!(queue.len(), 5);
        assert_eq!(index.tracks[queue[0]].id, raw_late);
        assert!(
            tree.context_queue(&index, album.as_str(), raw_late, 250)
                .is_none()
        );
        let cd10 = page["folders"][1]["ID"].as_str().unwrap();
        let direct = tree.page(&index, cd10, 0, 50).unwrap();
        let raw_middle = direct["tracks"][3]["RawID"].as_str().unwrap();
        let (queue, at) = tree.context_queue(&index, cd10, raw_middle, 250).unwrap();
        assert_eq!((queue.len(), at), (10, 3));
        assert_eq!(index.tracks[queue[at]].id, raw_middle);
        assert!(tree.context_queue(&index, cd, raw_middle, 250).is_none());
        assert!(tree.context_queue(&index, cd, raw_late, 0).is_none());
        assert_eq!(
            tree.page(&index, cd, 250, 50).unwrap()["tracks"]
                .as_array()
                .unwrap()
                .len(),
            10
        );
    }
    #[test]
    fn natural_numbers() {
        assert!(natural("cd 2", "cd 10").is_lt());
        assert!(natural("01 track", "02 track").is_lt());
    }
}
