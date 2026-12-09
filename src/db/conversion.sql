-- Ticker changes and mergers: a CONVERSION transaction on the new ticker names the old one here.
ALTER TABLE transactions ADD COLUMN from_ticker TEXT;
