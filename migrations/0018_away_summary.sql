-- When the summary "While you were away" begins. It isn't always the start
-- of the latest time away: one who leaves again before dismissing it gets
-- both in one summary. NULL means `away_since`.
ALTER TABLE members ADD COLUMN away_summary_since TEXT;
