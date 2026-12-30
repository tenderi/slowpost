-- Each new passkey challenge first clears the ones that have run out. Without
-- an index that reads every waiting challenge.
CREATE INDEX webauthn_challenges_expiry ON webauthn_challenges (expires_at);
