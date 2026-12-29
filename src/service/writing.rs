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
    /// The page that wrote each post last.
    last: HashMap<i64, String>,
}

/// Far more pages than a small forum has open; past it, start over.
const MAX_PAGES: usize = 5000;

impl Pages {
    pub fn wrote(&mut self, page: &str, post_id: i64) {
        if self.posts.len() >= MAX_PAGES || self.last.len() >= MAX_PAGES {
            *self = Pages::default();
        }
        // The form's own field: anything but the short name it was given
        // isn't worth remembering.
        if page.is_empty() || page.len() > 64 {
            self.last.remove(&post_id);
            return;
        }
        self.posts.insert(page.to_string(), post_id);
        self.last.insert(post_id, page.to_string());
    }

    /// The post was changed by something other than its last page.
    pub fn forget(&mut self, post_id: i64) {
        self.last.remove(&post_id);
    }

    pub fn post_of(&self, page: &str) -> Option<i64> {
        self.posts.get(page).copied()
    }

    pub fn is_last(&self, page: &str, post_id: i64) -> bool {
        self.last.get(&post_id).is_some_and(|p| p == page)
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
        p.wrote("a", 1);
        p.wrote("b", 1);
        assert!(p.is_last("b", 1) && !p.is_last("a", 1));
        assert_eq!(p.post_of("a"), Some(1));
        p.forget(1);
        assert!(!p.is_last("b", 1));
        // A page without a name is nobody's; it still ends the last one's.
        p.wrote("a", 2);
        p.wrote("", 2);
        assert!(!p.is_last("a", 2) && !p.is_last("", 2));
        for i in 0..2 * MAX_PAGES as i64 {
            p.wrote(&i.to_string(), i);
        }
        assert!(p.posts.len() <= MAX_PAGES);
    }
}
