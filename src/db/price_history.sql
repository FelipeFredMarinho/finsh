-- Daily closes as traded (not split-adjusted), fetched on demand for position charts.
CREATE TABLE price_history (
    ticker TEXT NOT NULL,
    date   TEXT NOT NULL,
    close  TEXT NOT NULL,
    PRIMARY KEY (ticker, date)
);
