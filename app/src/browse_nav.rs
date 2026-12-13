//! The library screen's own state, apart from the window: where the user has been (for
//! the back and forward buttons) and which tracks of the list are selected.

use std::collections::BTreeSet;

/// The ways through the library, as the side menu lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Albums,
    Artists,
    Genres,
    Titles,
}

impl View {
    pub const ALL: [View; 4] = [View::Albums, View::Artists, View::Genres, View::Titles];

    pub fn from_index(i: i32) -> Self {
        Self::ALL
            .get(usize::try_from(i).unwrap_or(0))
            .copied()
            .unwrap_or_default()
    }

    pub fn index(self) -> i32 {
        self as i32
    }

    /// The name kept in the settings.
    pub fn key(self) -> &'static str {
        match self {
            View::Albums => "albums",
            View::Artists => "artists",
            View::Genres => "genres",
            View::Titles => "titles",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|v| v.key() == key)
            .unwrap_or_default()
    }
}

/// One place in the library: the view, the artist or genre chosen in it, the artist
/// chosen in a genre, and the album open (its index in the library).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    pub view: View,
    pub group: Option<String>,
    pub sub: Option<String>,
    pub open: Option<usize>,
}

/// The places visited, as a browser keeps them.
#[derive(Debug, Clone, Default)]
pub struct History {
    places: Vec<Place>,
    at: usize,
}

impl History {
    /// Notes the place reached; anything ahead of the current place is forgotten.
    pub fn visit(&mut self, place: Place) {
        if self.places.get(self.at) == Some(&place) {
            return;
        }
        if !self.places.is_empty() {
            self.places.truncate(self.at + 1);
        }
        self.places.push(place);
        self.at = self.places.len() - 1;
    }

    pub fn back(&mut self) -> Option<Place> {
        if self.at == 0 || self.places.is_empty() {
            return None;
        }
        self.at -= 1;
        self.places.get(self.at).cloned()
    }

    pub fn forward(&mut self) -> Option<Place> {
        if self.at + 1 >= self.places.len() {
            return None;
        }
        self.at += 1;
        self.places.get(self.at).cloned()
    }
}

/// The selected tracks of the list (by track, so a new sort keeps them) and the row a
/// Shift+click extends from.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub tracks: BTreeSet<usize>,
    pub anchor: Option<usize>,
}

impl Selection {
    /// A click on `row` of `list` (track indexes in their shown order): alone, with
    /// Ctrl (adds or removes it), with Shift (the rows from the anchor to it).
    pub fn click(&mut self, list: &[usize], row: usize, ctrl: bool, shift: bool) {
        let Some(&track) = list.get(row) else {
            return;
        };
        match (shift, self.anchor.filter(|&a| a < list.len())) {
            (true, Some(anchor)) => {
                if !ctrl {
                    self.tracks.clear();
                }
                let (a, b) = (anchor.min(row), anchor.max(row));
                self.tracks.extend(&list[a..=b]);
            }
            _ if ctrl => {
                if !self.tracks.remove(&track) {
                    self.tracks.insert(track);
                }
                self.anchor = Some(row);
            }
            _ => {
                self.tracks.clear();
                self.tracks.insert(track);
                self.anchor = Some(row);
            }
        }
    }

    pub fn all(&mut self, list: &[usize]) {
        self.tracks = list.iter().copied().collect();
    }

    /// The selected tracks in the list's order.
    pub fn in_order(&self, list: &[usize]) -> Vec<usize> {
        list.iter()
            .copied()
            .filter(|t| self.tracks.contains(t))
            .collect()
    }

    /// Keeps only the tracks still listed (after a search).
    pub fn keep(&mut self, list: &[usize]) {
        let listed: BTreeSet<usize> = list.iter().copied().collect();
        self.tracks.retain(|t| listed.contains(t));
        if self.tracks.is_empty() {
            self.anchor = None;
        }
    }
}

/// What a key typed into a list adds to the text being looked for: letters typed less
/// than a second apart build one word, a longer pause starts again.
#[derive(Debug, Default)]
pub struct TypeAhead {
    text: String,
    at: Option<std::time::Instant>,
}

impl TypeAhead {
    pub fn push(&mut self, typed: &str, now: std::time::Instant) -> &str {
        if self
            .at
            .is_none_or(|t| now.duration_since(t) > std::time::Duration::from_secs(1))
        {
            self.text.clear();
        }
        self.text.push_str(typed);
        self.at = Some(now);
        &self.text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn place(view: View, group: Option<&str>, open: Option<usize>) -> Place {
        Place {
            view,
            group: group.map(Into::into),
            sub: None,
            open,
        }
    }

    #[test]
    fn back_and_forward_go_through_the_places_visited() {
        let mut h = History::default();
        h.visit(place(View::Albums, None, None));
        h.visit(place(View::Albums, None, Some(4)));
        h.visit(place(View::Albums, None, Some(4)));
        h.visit(place(View::Artists, Some("ABBA"), None));
        assert_eq!(h.back(), Some(place(View::Albums, None, Some(4))));
        assert_eq!(h.back(), Some(place(View::Albums, None, None)));
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), Some(place(View::Albums, None, Some(4))));
        // A new place drops what was ahead.
        h.visit(place(View::Titles, None, None));
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(), Some(place(View::Albums, None, Some(4))));
    }

    #[test]
    fn clicks_select_like_a_file_list() {
        let list = [10, 11, 12, 13, 14];
        let mut s = Selection::default();
        s.click(&list, 1, false, false);
        assert_eq!(s.in_order(&list), [11]);
        s.click(&list, 3, false, true);
        assert_eq!(s.in_order(&list), [11, 12, 13]);
        s.click(&list, 0, true, false);
        assert_eq!(s.in_order(&list), [10, 11, 12, 13]);
        s.click(&list, 2, true, false);
        assert_eq!(s.in_order(&list), [10, 11, 13]);
        s.click(&list, 4, false, false);
        assert_eq!(s.in_order(&list), [14]);
        // Kept by track when the list is sorted again.
        assert_eq!(s.in_order(&[14, 13, 12]), [14]);
        s.all(&list);
        s.keep(&[12, 99]);
        assert_eq!(s.in_order(&list), [12]);
    }

    #[test]
    fn typing_builds_a_word_until_a_pause() {
        let mut t = TypeAhead::default();
        let now = Instant::now();
        assert_eq!(t.push("b", now), "b");
        assert_eq!(t.push("e", now + Duration::from_millis(300)), "be");
        assert_eq!(t.push("m", now + Duration::from_secs(3)), "m");
    }

    #[test]
    fn views_are_saved_by_name() {
        for v in View::ALL {
            assert_eq!(View::from_key(v.key()), v);
            assert_eq!(View::from_index(v.index()), v);
        }
        assert_eq!(View::from_key("nope"), View::Albums);
    }
}
