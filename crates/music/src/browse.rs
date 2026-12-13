//! Ways through the library besides the albums: by artist, by genre, and every track in a
//! sortable list. Names sort as a person reads them: accents and case ignored, and a
//! leading "The " left out (The Beatles under B).

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::library::{Library, Track};

/// The artist of compilations (albums filed under "Various Artists" and the like).
pub const VARIOUS: &str = "Artistes divers";
/// Albums with no artist at all.
pub const UNKNOWN_ARTIST: &str = "Artiste inconnu";
/// Albums none of whose tracks has a genre.
pub const NO_GENRE: &str = "Sans genre";

/// One entry of the artist or genre list: its albums (indexes in [`Library::albums`],
/// in the library's order) and how many tracks they hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub albums: Vec<usize>,
    pub tracks: usize,
}

/// The columns of the track list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Column {
    #[default]
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Duration,
}

impl Column {
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => Self::Artist,
            2 => Self::Album,
            3 => Self::Genre,
            4 => Self::Year,
            5 => Self::Duration,
            _ => Self::Title,
        }
    }

    pub fn index(self) -> i32 {
        self as i32
    }
}

/// Lower case without accents: "Édith Piaf" → "edith piaf", "Mötley" → "motley".
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        for l in c.to_lowercase() {
            match l {
                'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => out.push('a'),
                'ç' | 'ć' | 'č' => out.push('c'),
                'ď' | 'đ' => out.push('d'),
                'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => out.push('e'),
                'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => out.push('i'),
                'ł' => out.push('l'),
                'ñ' | 'ń' | 'ň' => out.push('n'),
                'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => out.push('o'),
                'ř' => out.push('r'),
                'ś' | 'š' | 'ş' => out.push('s'),
                'ť' | 'ţ' => out.push('t'),
                'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => out.push('u'),
                'ý' | 'ÿ' => out.push('y'),
                'ź' | 'ż' | 'ž' => out.push('z'),
                'æ' => out.push_str("ae"),
                'œ' => out.push_str("oe"),
                'ß' => out.push_str("ss"),
                _ => out.push(l),
            }
        }
    }
    out
}

/// The key a name sorts by: folded, without a leading "The " or punctuation.
pub fn sort_key(name: &str) -> String {
    let f = fold(name.trim());
    let f = f.trim_start_matches(|c: char| !c.is_alphanumeric());
    f.strip_prefix("the ").unwrap_or(f).trim_start().to_owned()
}

/// Orders two names as [`sort_key`] does, the plain text breaking ties.
pub fn by_name(a: &str, b: &str) -> Ordering {
    sort_key(a).cmp(&sort_key(b)).then_with(|| a.cmp(b))
}

/// An album artist that means "several artists".
pub fn is_various(name: &str) -> bool {
    matches!(
        fold(name.trim()).as_str(),
        "various artists"
            | "various"
            | "va"
            | "v.a."
            | "artistes divers"
            | "artistes varies"
            | "divers"
            | "compilation"
            | "verschiedene interpreten"
            | "varios artistas"
    )
}

/// The name an album artist is listed under.
pub fn artist_name(artist: &str) -> String {
    let a = artist.trim();
    if a.is_empty() {
        UNKNOWN_ARTIST.to_owned()
    } else if is_various(a) {
        VARIOUS.to_owned()
    } else {
        a.to_owned()
    }
}

/// The genres of one tag: `Rock; Pop`, `Rock/Pop` and several values alike, without
/// repeats (case and accents ignored).
pub fn split_genres(tag: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in tag.split([';', '/', '\0', '|']) {
        let g = g.trim();
        if !g.is_empty() && !out.iter().any(|o| fold(o) == fold(g)) {
            out.push(g.to_owned());
        }
    }
    out
}

/// Groups by name, keeping the first spelling met for names that differ only by case
/// or accents; sorted by name, with `last` (the catch-all) at the end.
fn grouped(lib: &Library, entries: Vec<(String, usize)>, last: &[&str]) -> Vec<Group> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    for (name, a) in entries {
        let g = *index.entry(fold(&name)).or_insert_with(|| {
            groups.push(Group {
                name,
                albums: Vec::new(),
                tracks: 0,
            });
            groups.len() - 1
        });
        if !groups[g].albums.contains(&a) {
            groups[g].albums.push(a);
            groups[g].tracks += lib.albums[a].tracks.len();
        }
    }
    for g in &mut groups {
        g.albums.sort_unstable();
    }
    groups.sort_by(|a, b| {
        // Ordinary names first, then the catch-alls in the order given.
        let rank = |g: &Group| last.iter().position(|l| *l == g.name).map_or(0, |p| p + 1);
        rank(a)
            .cmp(&rank(b))
            .then_with(|| by_name(&a.name, &b.name))
    });
    groups
}

impl Library {
    /// The album artists of `albums` (indexes in [`Library::albums`]), compilations
    /// under [`VARIOUS`].
    /// An album credited to several (`Schubert; Eric Lu`) is under each of them.
    pub fn artists(&self, albums: &[usize]) -> Vec<Group> {
        let entries = albums
            .iter()
            .flat_map(|&a| {
                let names: Vec<&str> = self.albums[a]
                    .artist
                    .split(';')
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .collect();
                let names = if names.is_empty() { vec![""] } else { names };
                names.into_iter().map(move |n| (artist_name(n), a))
            })
            .collect();
        grouped(self, entries, &[VARIOUS, UNKNOWN_ARTIST])
    }

    /// The genres of an album: those of its tracks.
    pub fn album_genres(&self, album: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for &t in &self.albums[album].tracks {
            for g in self.tracks[t]
                .genre
                .as_deref()
                .map(split_genres)
                .unwrap_or_default()
            {
                if !out.iter().any(|o| fold(o) == fold(&g)) {
                    out.push(g);
                }
            }
        }
        out
    }

    /// The genres of `albums`; an album with several is in each.
    pub fn genres(&self, albums: &[usize]) -> Vec<Group> {
        let mut entries = Vec::new();
        for &a in albums {
            let gs = self.album_genres(a);
            if gs.is_empty() {
                entries.push((NO_GENRE.to_owned(), a));
            }
            entries.extend(gs.into_iter().map(|g| (g, a)));
        }
        grouped(self, entries, &[NO_GENRE])
    }

    /// Tracks whose title, artist, album or genre holds every word of `query`
    /// (case and accents ignored), in the library's order.
    pub fn search_tracks(&self, query: &str) -> Vec<usize> {
        let words: Vec<String> = query.split_whitespace().map(fold).collect();
        (0..self.tracks.len())
            .filter(|&i| {
                if words.is_empty() {
                    return true;
                }
                let t = &self.tracks[i];
                let text = fold(&format!(
                    "{} {} {} {} {}",
                    t.title,
                    t.artist.as_deref().unwrap_or(""),
                    t.album_title(),
                    t.album_artist().unwrap_or(""),
                    t.genre.as_deref().unwrap_or("")
                ));
                words.iter().all(|w| text.contains(w.as_str()))
            })
            .collect()
    }

    /// Sorts tracks by a column, then by artist, album, disc and number so that equal
    /// values keep albums in order. Missing values go last either way.
    pub fn sort_tracks(&self, tracks: &mut [usize], column: Column, descending: bool) {
        let album_order = |t: &Track| {
            (
                sort_key(t.album_artist().unwrap_or("")),
                sort_key(&t.album_title()),
                t.disc.unwrap_or(1),
                t.number.unwrap_or(u32::MAX),
            )
        };
        let text = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(sort_key);
        tracks.sort_by_cached_key(|&i| {
            let t = &self.tracks[i];
            let key: (Option<String>, Option<u64>) = match column {
                Column::Title => (text(Some(&t.title)), None),
                Column::Artist => (text(t.artist.as_deref().or(t.album_artist())), None),
                Column::Album => (text(Some(&t.album_title())), None),
                Column::Genre => (text(t.genre.as_deref()), None),
                Column::Year => (None, t.year.map(u64::from)),
                Column::Duration => (None, Some(t.duration_s.round() as u64)),
            };
            (key.0.is_none() && key.1.is_none(), key, album_order(t))
        });
        if descending {
            // Reverse the values, not the missing ones: those stay at the end.
            let present = tracks
                .iter()
                .take_while(|&&i| {
                    let t = &self.tracks[i];
                    match column {
                        Column::Title => !t.title.is_empty(),
                        Column::Artist => t.artist.is_some() || t.album_artist().is_some(),
                        Column::Album => !t.album_title().is_empty(),
                        Column::Genre => t.genre.is_some(),
                        Column::Year => t.year.is_some(),
                        Column::Duration => true,
                    }
                })
                .count();
            tracks[..present].reverse();
        }
    }

    /// The text of a track's cell in a column, for jumping to a row by typing.
    pub fn cell(&self, track: usize, column: Column) -> String {
        let t = &self.tracks[track];
        match column {
            Column::Title => t.title.clone(),
            Column::Artist => t
                .artist
                .clone()
                .or_else(|| t.album_artist().map(str::to_owned))
                .unwrap_or_default(),
            Column::Album => t.album_title(),
            Column::Genre => t.genre.clone().unwrap_or_default(),
            Column::Year => t.year.map(|y| y.to_string()).unwrap_or_default(),
            Column::Duration => String::new(),
        }
    }
}

/// The first of `names` whose sort key starts with what was typed, if any.
pub fn type_ahead<'a>(names: impl IntoIterator<Item = &'a str>, typed: &str) -> Option<usize> {
    let typed = fold(typed);
    if typed.is_empty() {
        return None;
    }
    let names: Vec<&str> = names.into_iter().collect();
    names
        .iter()
        .position(|n| sort_key(n).starts_with(&typed))
        .or_else(|| names.iter().position(|n| fold(n).starts_with(&typed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Track;

    fn t(album: &str, album_artist: &str, artist: &str, title: &str, genre: Option<&str>) -> Track {
        Track {
            path: format!("m/{album}/{title}.flac").into(),
            title: title.into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            album_artist: (!album_artist.is_empty()).then(|| album_artist.into()),
            number: Some(1),
            disc: None,
            year: Some(2000),
            genre: genre.map(Into::into),
            duration_s: 180.0,
            size: 1,
            modified: 1,
            cover: None,
        }
    }

    #[test]
    fn names_sort_as_read() {
        assert_eq!(fold("Édith Piaf"), "edith piaf");
        assert_eq!(fold("Mötley Crüe"), "motley crue");
        assert_eq!(fold("Œuvre"), "oeuvre");
        assert_eq!(sort_key("The Beatles"), "beatles");
        assert_eq!(sort_key("  \"Weird Al\" Yankovic"), "weird al\" yankovic");
        assert_eq!(sort_key("Theatre of Tragedy"), "theatre of tragedy");
        let mut names = vec!["Zebra", "The Beatles", "Édith Piaf", "abba", "Eagles"];
        names.sort_by(|a, b| by_name(a, b));
        assert_eq!(
            names,
            ["abba", "The Beatles", "Eagles", "Édith Piaf", "Zebra"]
        );
    }

    #[test]
    fn genres_are_split_and_merged() {
        assert_eq!(split_genres("Rock; Pop"), ["Rock", "Pop"]);
        assert_eq!(split_genres("Rock/Pop/rock"), ["Rock", "Pop"]);
        assert_eq!(split_genres("Électro\0Electro;  "), ["Électro"]);
        assert!(split_genres(" ; ").is_empty());
    }

    #[test]
    fn artists_and_genres_group_the_albums() {
        let lib = Library::from_tracks(vec![
            t(
                "Abbey Road",
                "The Beatles",
                "The Beatles",
                "Come Together",
                Some("Rock"),
            ),
            t("Hits", "Various Artists", "X", "One", Some("Pop; Rock")),
            t("Hits", "Various Artists", "Y", "Two", Some("pop")),
            t("Arrival", "ABBA", "ABBA", "Dancing Queen", Some("Pop")),
            t("Demo", "", "", "Untitled", None),
            t(
                "Chansons",
                "Édith Piaf",
                "Édith Piaf",
                "La Vie en rose",
                Some("Chanson"),
            ),
            t("Duos", "ABBA; Édith Piaf", "ABBA", "Imagined", Some("Pop")),
        ]);
        let all: Vec<usize> = (0..lib.albums.len()).collect();
        let artists = lib.artists(&all);
        let names: Vec<&str> = artists.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            ["ABBA", "The Beatles", "Édith Piaf", VARIOUS, UNKNOWN_ARTIST]
        );
        let various = &artists[3];
        assert_eq!((various.albums.len(), various.tracks), (1, 2));
        // The duet is under both of its artists.
        assert_eq!(artists[0].albums.len(), 2);
        assert_eq!(artists[2].albums.len(), 2);

        let genres = lib.genres(&all);
        let names: Vec<&str> = genres.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Chanson", "Pop", "Rock", NO_GENRE]);
        // "Pop" and "pop" are one genre; the compilation is in Pop and in Rock.
        assert_eq!(genres[1].albums.len(), 3);
        assert_eq!(genres[2].albums.len(), 2);

        // Only the albums given count: a search narrows the lists.
        let abba = lib.search("dancing");
        assert_eq!(lib.artists(&abba).len(), 1);
    }

    #[test]
    fn tracks_search_and_sort() {
        let mut a = t("B side", "Zed", "Zed", "Écho", Some("Rock"));
        a.year = None;
        let mut b = t("A side", "The Alpha", "The Alpha", "delta", None);
        b.duration_s = 60.0;
        let c = t("C side", "Beta", "Beta", "Alpha", Some("Jazz"));
        let lib = Library::from_tracks(vec![a, b, c]);
        let title = |v: &[usize]| -> Vec<String> {
            v.iter().map(|&i| lib.tracks[i].title.clone()).collect()
        };
        assert_eq!(title(&lib.search_tracks("echo")), ["Écho"]);
        assert_eq!(title(&lib.search_tracks("jazz")), ["Alpha"]);
        assert_eq!(lib.search_tracks("").len(), 3);

        let mut all = lib.search_tracks("");
        lib.sort_tracks(&mut all, Column::Title, false);
        assert_eq!(title(&all), ["Alpha", "delta", "Écho"]);
        lib.sort_tracks(&mut all, Column::Title, true);
        assert_eq!(title(&all), ["Écho", "delta", "Alpha"]);
        // "The Alpha" sorts under A.
        lib.sort_tracks(&mut all, Column::Artist, false);
        assert_eq!(title(&all), ["delta", "Alpha", "Écho"]);
        // Missing years last, ascending and descending.
        lib.sort_tracks(&mut all, Column::Year, true);
        assert_eq!(title(&all).last().unwrap(), "Écho");
        lib.sort_tracks(&mut all, Column::Genre, false);
        assert_eq!(title(&all), ["Alpha", "Écho", "delta"]);
        lib.sort_tracks(&mut all, Column::Duration, false);
        assert_eq!(title(&all)[0], "delta");
    }

    #[test]
    fn typing_jumps_to_a_name() {
        let names = ["ABBA", "The Beatles", "Bob Marley", "Édith Piaf"];
        assert_eq!(type_ahead(names, "b"), Some(1));
        assert_eq!(type_ahead(names, "bo"), Some(2));
        assert_eq!(type_ahead(names, "e"), Some(3));
        assert_eq!(type_ahead(names, "the"), Some(1));
        assert_eq!(type_ahead(names, "x"), None);
    }
}
