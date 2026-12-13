//! The music on this computer: chosen folders, scanned for MP3, FLAC and WAV files.
//!
//! The scan keeps an index (JSON in the cache folder): a file whose size and date have
//! not changed is not read again, so a restart is quick. Embedded covers are copied
//! once per album into the cache folder, where the window and the receiver read them.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use lofty::picture::PictureType;
use lofty::prelude::*;
use serde::{Deserialize, Serialize};

pub const EXTENSIONS: [&str; 3] = ["mp3", "flac", "wav"];
// 3: genres.
const INDEX_VERSION: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<u16>,
    /// As tagged: may hold several genres (`Rock; Pop`), see [`crate::browse`].
    #[serde(default)]
    pub genre: Option<String>,
    pub duration_s: f64,
    pub size: u64,
    pub modified: u64,
    pub cover: Option<PathBuf>,
}

impl Track {
    pub fn mime(&self) -> &'static str {
        dlna::mime_for(&self.path).unwrap_or("audio/mpeg")
    }

    /// The artist the album is filed under.
    pub fn album_artist(&self) -> Option<&str> {
        self.album_artist.as_deref().or(self.artist.as_deref())
    }

    /// Album title, or the name of the folder for loose files.
    pub fn album_title(&self) -> String {
        self.album.clone().unwrap_or_else(|| {
            self.path
                .parent()
                .and_then(|p| p.file_name())
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub title: String,
    pub artist: String,
    pub year: Option<u16>,
    pub cover: Option<PathBuf>,
    /// Indexes in [`Library::tracks`], in disc and track order.
    pub tracks: Vec<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    tracks: Vec<Track>,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
}

/// A stable hash (FNV-1a) for cache file names.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => walk(&p, out),
            Ok(t) if t.is_file() && is_audio(&p) => out.push(p),
            _ => {}
        }
    }
}

/// A picture next to the files (`cover.jpg`, `folder.jpg`, `front.png`…).
fn folder_cover(dir: &Path) -> Option<PathBuf> {
    let names = ["cover", "folder", "front", "albumart"];
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            names.contains(&stem.as_str()) && matches!(ext.as_str(), "jpg" | "jpeg" | "png")
        })
        .collect();
    found.sort_by_key(|p| {
        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        names.iter().position(|n| *n == stem)
    });
    found.into_iter().next()
}

/// Reads one file's tags; copies its embedded cover into `covers` when the album has
/// none there yet.
fn read_track(path: &Path, size: u64, modified: u64, covers: &Path) -> Track {
    let mut t = Track {
        path: path.to_owned(),
        title: path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
        artist: None,
        album: None,
        album_artist: None,
        number: None,
        disc: None,
        year: None,
        genre: None,
        duration_s: 0.0,
        size,
        modified,
        cover: None,
    };
    let Ok(file) = lofty::read_from_path(path) else {
        t.cover = path.parent().and_then(folder_cover);
        return t;
    };
    t.duration_s = file.properties().duration().as_secs_f64();
    let clean = |s: Option<std::borrow::Cow<'_, str>>| {
        s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    };
    if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
        if let Some(title) = clean(tag.title()) {
            t.title = title;
        }
        t.artist = clean(tag.artist());
        t.album = clean(tag.album());
        t.album_artist = tag
            .get_string(ItemKey::AlbumArtist)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        t.number = tag.track();
        t.disc = tag.disk();
        t.year = tag.date().map(|d| d.year);
        t.genre = clean(tag.genre());
        let pic = tag
            .pictures()
            .iter()
            .find(|p| p.pic_type() == PictureType::CoverFront)
            .or_else(|| tag.pictures().first());
        if let Some(pic) = pic {
            let ext = match pic.mime_type().map(|m| m.as_str()) {
                Some("image/png") => "png",
                _ => "jpg",
            };
            let key = format!("{}\u{1}{}", t.album_artist().unwrap_or(""), t.album_title());
            let file = covers.join(format!("{:016x}.{ext}", fnv(&key.to_lowercase())));
            if file.exists() || fs::write(&file, pic.data()).is_ok() {
                t.cover = Some(file);
            }
        }
    }
    if t.cover.is_none() {
        t.cover = path.parent().and_then(folder_cover);
    }
    t
}

/// A folder holding one disc of an album: `1`, `CD 2`, `Disc 3`, `Disque 1`.
fn disc_folder(name: &str) -> Option<u32> {
    let lower = name.trim().to_lowercase();
    let rest = ["cd", "disc", "disque", "disk"]
        .iter()
        .find_map(|p| lower.strip_prefix(p))
        .unwrap_or(&lower);
    rest.trim_start_matches([' ', '_', '-']).parse().ok()
}

/// Untagged files (CD rips in WAV, mostly): album, artist, disc and track number from
/// the folders (`Artist/Album/[Disc]/NN Title.wav`) and the file name.
fn fill_from_folders(t: &mut Track, root: &Path) {
    let name = |p: &Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let below_root = |p: &Path| p != root && p.starts_with(root);
    if t.number.is_none() {
        let stem = t.path.file_stem().map(|s| s.to_string_lossy().into_owned());
        if let Some(stem) = stem {
            let digits: String = stem.chars().take_while(char::is_ascii_digit).collect();
            if let (Ok(n), true) = (digits.parse::<u32>(), digits.len() <= 3) {
                t.number = Some(n);
                if t.title == stem {
                    let rest = stem[digits.len()..].trim_start_matches([' ', '-', '_', '.']);
                    if !rest.is_empty() {
                        t.title = rest.to_owned();
                    }
                }
            }
        }
    }
    if t.album.is_some() {
        return;
    }
    let Some(mut dir) = t.path.parent().filter(|d| below_root(d)) else {
        return;
    };
    let mut album = name(dir);
    if let Some(n) = disc_folder(&album)
        && let Some(up) = dir.parent().filter(|d| below_root(d))
    {
        if up.parent().is_some_and(below_root) {
            // Artist/Album/1: a disc of the album.
            t.disc = t.disc.or(Some(n));
            dir = up;
            album = name(dir);
        } else {
            // Artist/1: the artist's first album.
            album = format!("{} {album}", name(up));
        }
    }
    t.album = Some(album);
    if t.artist.is_none()
        && let Some(up) = dir.parent().filter(|d| below_root(d))
    {
        t.artist = Some(name(up));
    }
}

fn index_path(cache: &Path) -> PathBuf {
    cache.join("library.json")
}

impl Library {
    /// The library as last scanned (empty when there is no index yet).
    pub fn load(cache: &Path) -> Self {
        let index: Index = fs::read(index_path(cache))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(|i: &Index| i.version == INDEX_VERSION)
            .unwrap_or_default();
        Self::from_tracks(index.tracks)
    }

    /// Scans `folders`, reusing what the index knows about unchanged files, and saves
    /// the new index. `progress` gets the number of files done and the total.
    pub fn scan(folders: &[PathBuf], cache: &Path, mut progress: impl FnMut(usize, usize)) -> Self {
        let covers = cache.join("covers");
        let _ = fs::create_dir_all(&covers);
        let old: HashMap<PathBuf, Track> = Self::load(cache)
            .tracks
            .into_iter()
            .map(|t| (t.path.clone(), t))
            .collect();
        let mut files = Vec::new();
        let mut roots = Vec::new();
        for f in folders {
            let before = files.len();
            walk(f, &mut files);
            roots.extend(std::iter::repeat_n(f.as_path(), files.len() - before));
        }
        let total = files.len();
        let mut tracks = Vec::with_capacity(total);
        for (i, (path, root)) in files.into_iter().zip(roots).enumerate() {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            let known = old
                .get(&path)
                .filter(|t| t.size == meta.len() && t.modified == modified)
                .filter(|t| t.cover.as_ref().is_none_or(|c| c.exists()));
            tracks.push(match known {
                Some(t) => t.clone(),
                None => {
                    let mut t = read_track(&path, meta.len(), modified, &covers);
                    fill_from_folders(&mut t, root);
                    t
                }
            });
            if i % 25 == 0 || i + 1 == total {
                progress(i + 1, total);
            }
        }
        let index = Index {
            version: INDEX_VERSION,
            tracks,
        };
        if let Ok(json) = serde_json::to_vec(&index) {
            let _ = fs::create_dir_all(cache);
            let _ = fs::write(index_path(cache), json);
        }
        Self::from_tracks(index.tracks)
    }

    /// Groups the tracks into albums (by album artist and title), sorted by artist,
    /// year and title.
    pub fn from_tracks(tracks: Vec<Track>) -> Self {
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut albums: Vec<Album> = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            let artist = t.album_artist().unwrap_or("").to_owned();
            let title = t.album_title();
            // Loose files of one folder are one album, whatever their artists.
            let key = if t.album.is_none() {
                format!(
                    "dir\u{1}{}",
                    t.path.parent().unwrap_or(Path::new("")).display()
                )
            } else {
                format!("{}\u{1}{}", artist.to_lowercase(), title.to_lowercase())
            };
            let a = *keys.entry(key).or_insert_with(|| {
                albums.push(Album {
                    title,
                    artist: artist.clone(),
                    year: None,
                    cover: None,
                    tracks: Vec::new(),
                });
                albums.len() - 1
            });
            let album = &mut albums[a];
            album.tracks.push(i);
            album.year = album.year.or(t.year);
            if album.cover.is_none() {
                album.cover = t.cover.clone();
            }
            if album.artist.is_empty() {
                album.artist = artist;
            }
        }
        for a in &mut albums {
            a.tracks.sort_by_key(|&i| {
                let t = &tracks[i];
                (
                    t.disc.unwrap_or(1),
                    t.number.unwrap_or(u32::MAX),
                    t.path.clone(),
                )
            });
        }
        albums.sort_by_cached_key(|a| {
            (
                a.artist.to_lowercase(),
                a.year.unwrap_or(0),
                a.title.to_lowercase(),
            )
        });
        Self { tracks, albums }
    }

    /// Albums whose title or artist, or one of whose tracks, contains every word of
    /// `query` (case ignored). An empty query gives every album.
    pub fn search(&self, query: &str) -> Vec<usize> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return (0..self.albums.len()).collect();
        }
        self.albums
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                let mut text = format!("{} {}", a.title, a.artist).to_lowercase();
                for &i in &a.tracks {
                    let t = &self.tracks[i];
                    text.push(' ');
                    text.push_str(&t.title.to_lowercase());
                    if let Some(ar) = &t.artist {
                        text.push(' ');
                        text.push_str(&ar.to_lowercase());
                    }
                }
                words.iter().all(|w| text.contains(w))
            })
            .map(|(i, _)| i)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &str, title: &str, album: Option<&str>, artist: &str, n: u32) -> Track {
        Track {
            path: path.into(),
            title: title.into(),
            artist: Some(artist.into()),
            album: album.map(Into::into),
            album_artist: None,
            number: Some(n),
            disc: None,
            year: Some(2001),
            genre: None,
            duration_s: 200.0,
            size: 1,
            modified: 1,
            cover: None,
        }
    }

    #[test]
    fn groups_and_searches() {
        let lib = Library::from_tracks(vec![
            track("m/b/2.flac", "Deux", Some("Bleu"), "Zed", 2),
            track("m/b/1.flac", "Un", Some("Bleu"), "Zed", 1),
            track("m/a/x.mp3", "Intro", Some("Alpha"), "Ana", 1),
            track("m/loose/y.mp3", "Y", None, "Someone", 1),
            track("m/loose/z.mp3", "Z", None, "Other", 1),
        ]);
        let names: Vec<&str> = lib.albums.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(names, ["Alpha", "loose", "Bleu"]);
        let bleu = &lib.albums[2];
        let order: Vec<&str> = bleu
            .tracks
            .iter()
            .map(|&i| lib.tracks[i].title.as_str())
            .collect();
        assert_eq!(order, ["Un", "Deux"]);
        assert_eq!(lib.search("zed deux"), [2]);
        assert_eq!(lib.search("ALPHA"), [0]);
        assert_eq!(lib.search("").len(), 3);
        assert!(lib.search("nothing").is_empty());
    }

    #[test]
    fn untagged_files_take_their_folders() {
        let root = Path::new("M");
        let mut t = track(
            "M/Daft Punk/RAM/2/03 Track03.wav",
            "03 Track03",
            None,
            "x",
            0,
        );
        t.artist = None;
        t.number = None;
        fill_from_folders(&mut t, root);
        assert_eq!(t.album.as_deref(), Some("RAM"));
        assert_eq!(t.artist.as_deref(), Some("Daft Punk"));
        assert_eq!((t.disc, t.number), (Some(2), Some(3)));
        assert_eq!(t.title, "Track03");

        let mut t = track(
            "M/Led Zeppelin/1/01 Good Times.wav",
            "01 Good Times",
            None,
            "x",
            0,
        );
        t.artist = None;
        t.number = None;
        fill_from_folders(&mut t, root);
        assert_eq!(t.album.as_deref(), Some("Led Zeppelin 1"));
        assert_eq!(t.artist.as_deref(), Some("Led Zeppelin"));

        let mut t = track("M/song.wav", "song", None, "x", 0);
        t.artist = None;
        fill_from_folders(&mut t, root);
        assert_eq!(t.album, None);
        assert_eq!(disc_folder("CD 2"), Some(2));
        assert_eq!(disc_folder("Act 1"), None);
    }

    #[test]
    fn scans_a_folder_and_keeps_an_index() {
        let root = std::env::temp_dir().join(format!("music-test-{}", std::process::id()));
        let music = root.join("music").join("Album");
        let cache = root.join("cache");
        fs::create_dir_all(&music).unwrap();
        // Not a real MP3: read without tags, named after the file.
        fs::write(music.join("01 Song.mp3"), b"not audio").unwrap();
        fs::write(music.join("cover.jpg"), b"jpg").unwrap();
        fs::write(music.join("notes.txt"), b"x").unwrap();
        let lib = Library::scan(&[root.join("music")], &cache, |_, _| {});
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.tracks[0].title, "Song");
        assert_eq!(lib.tracks[0].number, Some(1));
        assert_eq!(lib.albums[0].title, "Album");
        assert_eq!(lib.albums[0].cover, Some(music.join("cover.jpg")));
        assert_eq!(Library::load(&cache).tracks, lib.tracks);
        let _ = fs::remove_dir_all(&root);
    }
}
