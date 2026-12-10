-- Proventos companies and funds have declared, cached from B3 per ticker.
CREATE TABLE announced_proventos (
    ticker      TEXT NOT NULL,
    kind        TEXT NOT NULL,
    record_date TEXT NOT NULL,
    pay_date    TEXT,
    rate        TEXT NOT NULL,
    related_to  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX announced_proventos_ticker ON announced_proventos(ticker);

-- When each ticker was last checked, so B3 is asked at most a couple of times a day.
CREATE TABLE provento_checks (
    ticker     TEXT PRIMARY KEY,
    checked_at TEXT NOT NULL
);
