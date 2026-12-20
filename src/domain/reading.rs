//! Reading a long thread: which already-read posts to fold away.

use std::ops::Range;

/// Read posts kept in view just above the first unread one, for context.
pub const KEEP_BEFORE_UNREAD: usize = 3;
/// Fewer read posts than this aren't worth a fold.
pub const FOLD_MIN: usize = 8;

/// The posts (by index) to fold, given how many there are and the index of
/// the reader's first unread post. The opening post and the last few read
/// posts stay in view. A thread with nothing unread opens from the
/// beginning, unfolded, as do short runs of read posts.
pub fn fold(len: usize, first_unread: Option<usize>) -> Option<Range<usize>> {
    let first_unread = first_unread.filter(|&f| f < len)?;
    let end = first_unread.checked_sub(KEEP_BEFORE_UNREAD)?;
    (end > FOLD_MIN).then_some(1..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_the_middle_of_a_long_read_run() {
        // 0 is the opening post; 20 is the first unread.
        assert_eq!(fold(30, Some(20)), Some(1..17));
        // Exactly enough to fold.
        assert_eq!(
            fold(30, Some(1 + FOLD_MIN + KEEP_BEFORE_UNREAD)),
            Some(1..9)
        );
        assert_eq!(fold(30, Some(FOLD_MIN + KEEP_BEFORE_UNREAD)), None);
    }

    #[test]
    fn leaves_short_read_and_unread_threads_alone() {
        assert_eq!(fold(30, None), None);
        assert_eq!(fold(30, Some(0)), None);
        assert_eq!(fold(30, Some(2)), None);
        assert_eq!(fold(5, Some(40)), None);
    }
}
