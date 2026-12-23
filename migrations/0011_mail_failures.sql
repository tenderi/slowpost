-- The newest emails the mail relay refused, for the admin health page. No
-- recipient is kept: the page is about the relay, not about members.
CREATE TABLE mail_failures (
  id INTEGER PRIMARY KEY,
  at TEXT NOT NULL,
  error TEXT NOT NULL
);
