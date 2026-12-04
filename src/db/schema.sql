-- Money and quantities are stored as TEXT decimals to avoid float rounding.
-- Dates are ISO 'YYYY-MM-DD'.

CREATE TABLE assets (
    id      INTEGER PRIMARY KEY,
    ticker  TEXT NOT NULL UNIQUE,
    name    TEXT NOT NULL DEFAULT '',
    class   TEXT NOT NULL,
    currency TEXT NOT NULL DEFAULT 'BRL'
);

CREATE TABLE transactions (
    id          INTEGER PRIMARY KEY,
    asset_id    INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    date        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    quantity    TEXT NOT NULL,
    price       TEXT NOT NULL,
    fees        TEXT NOT NULL DEFAULT '0',
    broker      TEXT NOT NULL DEFAULT '',
    note        TEXT NOT NULL DEFAULT '',
    import_hash TEXT UNIQUE
);
CREATE INDEX transactions_asset ON transactions(asset_id, date);

CREATE TABLE dividends (
    id          INTEGER PRIMARY KEY,
    asset_id    INTEGER NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
    pay_date    TEXT NOT NULL,
    kind        TEXT NOT NULL,
    gross       TEXT NOT NULL,
    tax         TEXT NOT NULL DEFAULT '0',
    import_hash TEXT UNIQUE
);
CREATE INDEX dividends_asset ON dividends(asset_id, pay_date);

CREATE TABLE fixed_income (
    id             INTEGER PRIMARY KEY,
    name           TEXT NOT NULL,
    issuer         TEXT NOT NULL DEFAULT '',
    product        TEXT NOT NULL,
    indexer        TEXT NOT NULL,
    rate           TEXT NOT NULL,
    principal      TEXT NOT NULL,
    start_date     TEXT NOT NULL,
    maturity_date  TEXT NOT NULL,
    broker         TEXT NOT NULL DEFAULT '',
    tax_exempt     INTEGER NOT NULL DEFAULT 0,
    manual_value   TEXT,
    redeemed_on    TEXT,
    redeemed_value TEXT
);

CREATE TABLE quote_cache (
    ticker     TEXT PRIMARY KEY,
    price      TEXT NOT NULL,
    prev_close TEXT,
    fetched_at TEXT NOT NULL
);

-- series: 12 = daily CDI, 433 = monthly IPCA (Banco Central SGS codes)
CREATE TABLE index_rates (
    series INTEGER NOT NULL,
    date   TEXT NOT NULL,
    value  TEXT NOT NULL,
    PRIMARY KEY (series, date)
);
