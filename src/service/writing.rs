//! Writing that is open on more than one page. A draft can be started on one
//! computer and finished on another, so a page left open somewhere may hold
//! older text than the server does. Each writing form says which text it was
//! drawn from (`version`), and which page it is; `Pages` remembers which page
//! wrote a draft last. Together they tell a page going on with its own draft
//! from one about to put old text over newer.

use super::sha256_hex;
use std::collections::HashMap;

/// Names the text a form was drawn from. "new" when nothing was stored.
pub fn version(stored: Option<(Option<&str>, &str)>) -> String {
    match stored {
        None => "new".into(),
        Some((title, body)) => {
            sha256_hex(&format!("{}\0{body}", title.unwrap_or("")))[..16].to_string()
        }
    }
}

/// Which open page wrote which post, since the program started. After a
/// restart the versions decide alone, which only means asking once more.
///
/// The lock around it is held while a form is checked and saved, so that two
/// requests from a double click are handled one after the other.
#[derive(Default)]
pub struct Pages {
    /// The post each page wrote.
    posts: HashMap<String, i64>,
    /// The page that wrote each post last ("" if it had no name), and which
    /// write that was.
    last: HashMap<i64, (String, u64)>,
    /// How many writes there have been.
    writes: u64,
    /// The latest turn stored from each page.
    turns: HashMap<String, (String, u64)>,
}

/// The script numbers what it sends: "abc-7" is the seventh request since the
/// page was loaded, and "abc" that loading. (The browser may show a page again
/// from its cache, under the same name, and count from one.)
fn turn(s: &str) -> Option<(&str, u64)> {
    let (load, n) = s.split_once('-')?;
    (load.len() <= 32).then_some((load, n.parse().ok()?))
}

/// Far more pages than a small forum has open; past it, start over.
const MAX_PAGES: usize = 5000;

impl Pages {
    /// A page's text was stored. Returns a number for `untouched`.
    pub fn wrote(&mut self, page: &str, sent_as: &str, post_id: i64) -> u64 {
        if self.posts.len() >= MAX_PAGES || self.last.len() >= MAX_PAGES {
            let writes = self.writes;
            *self = Pages::default();
            self.writes = writes;
        }
        self.writes += 1;
        // The form's own field: anything but the short name it was given
        // isn't worth remembering.
        let page = if page.len() > 64 { "" } else { page };
        self.last.insert(post_id, (page.to_string(), self.writes));
        if !page.is_empty() {
            self.posts.insert(page.to_string(), post_id);
            // One turn a page, so this never outgrows `posts`.
            match turn(sent_as) {
                Some((load, n)) => self.turns.insert(page.to_string(), (load.to_string(), n)),
                None => self.turns.remove(page),
            };
        }
        self.writes
    }

    /// Whether nothing has been written in the post since `wrote` gave this
    /// number.
    pub fn untouched(&self, post_id: i64, write: u64) -> bool {
        self.last.get(&post_id).is_some_and(|(_, w)| *w == write)
    }

    /// Whether something the page sent after this has been stored already.
    /// The last save of a page being closed can overtake the one before it.
    pub fn is_late(&self, page: &str, sent_as: &str) -> bool {
        match (self.turns.get(page), turn(sent_as)) {
            (Some((load, latest)), Some((l, n))) => load == l && n < *latest,
            _ => false,
        }
    }

    /// The post was changed by something other than its last page.
    pub fn forget(&mut self, post_id: i64) {
        self.last.remove(&post_id);
    }

    pub fn post_of(&self, page: &str) -> Option<i64> {
        self.posts.get(page).copied()
    }

    pub fn is_last(&self, page: &str, post_id: i64) -> bool {
        !page.is_empty() && self.last.get(&post_id).is_some_and(|(p, _)| p == page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_and_pages() {
        assert_eq!(version(None), "new");
        let v = version(Some((Some("T"), "body")));
        assert_eq!(v, version(Some((Some("T"), "body"))));
        assert_ne!(v, version(Some((Some("Tb"), "ody"))));
        assert_ne!(v, version(Some((None, "body"))));

        let mut p = Pages::default();
        p.wrote("a", "", 1);
        p.wrote("b", "", 1);
        assert!(p.is_last("b", 1) && !p.is_last("a", 1));
        assert_eq!(p.post_of("a"), Some(1));
        p.forget(1);
        assert!(!p.is_last("b", 1));
        // A page without a name is nobody's; it still ends the last one's.
        p.wrote("a", "", 2);
        p.wrote("", "", 2);
        assert!(!p.is_last("a", 2) && !p.is_last("", 2));
        let first = p.wrote("", "", 3);
        assert!(p.untouched(3, first) && !p.untouched(4, first));
        let second = p.wrote("a", "", 3);
        assert!(!p.untouched(3, first) && p.untouched(3, second));
        p.forget(3);
        assert!(!p.untouched(3, second));
        for i in 0..2 * MAX_PAGES as i64 {
            p.wrote(&i.to_string(), "x-1", i);
        }
        assert!(p.posts.len() <= MAX_PAGES && p.turns.len() <= MAX_PAGES);
    }

    #[test]
    fn a_page_overtakes_itself() {
        let mut p = Pages::default();
        assert!(!p.is_late("a", "x-1"));
        p.wrote("a", "x-10", 1);
        assert!(p.is_late("a", "x-9") && !p.is_late("a", "x-11"));
        // Another page, the same one loaded again, or no script at all.
        assert!(!p.is_late("b", "x-9") && !p.is_late("a", "y-1"));
        assert!(!p.is_late("a", "") && !p.is_late("a", "x-") && !p.is_late("a", "9"));
        p.wrote("a", "y-1", 1);
        assert!(!p.is_late("a", "y-2") && !p.is_late("a", "x-9"));
        p.wrote("a", "", 1);
        assert!(!p.is_late("a", "y-0"));
    }
}
