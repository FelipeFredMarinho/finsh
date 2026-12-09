-- Proventos paid on subscription receipts (HGLG13, IRDM14, ITSA10, …) belong to the fund or
-- share the receipts convert into: move them there, along with their import hashes so
-- re-importing a file still recognizes them.
CREATE TEMP TABLE receipt_map AS
SELECT id AS from_id,
       ticker AS from_ticker,
       substr(ticker, 1, 4) || CASE substr(ticker, 5)
           WHEN '9' THEN '3'
           WHEN '10' THEN '4'
           ELSE '11'
       END AS to_ticker,
       CASE WHEN substr(ticker, 5) IN ('13', '14', '15') THEN 'FII' ELSE 'STOCK' END AS class
FROM assets
WHERE length(ticker) BETWEEN 5 AND 6
  AND substr(ticker, 5) IN ('9', '10', '13', '14', '15');

INSERT INTO assets (ticker, class)
SELECT DISTINCT m.to_ticker, m.class
FROM receipt_map m
WHERE NOT EXISTS (SELECT 1 FROM assets a WHERE a.ticker = m.to_ticker);

UPDATE dividends
SET asset_id = (
        SELECT a.id FROM receipt_map m JOIN assets a ON a.ticker = m.to_ticker
        WHERE m.from_id = dividends.asset_id
    ),
    import_hash = (
        SELECT CASE
            -- Never collide with a provento already on the main ticker.
            WHEN EXISTS (SELECT 1 FROM dividends d2 WHERE d2.import_hash = moved) THEN moved || '|receipt'
            ELSE moved
        END
        FROM (
            SELECT replace(dividends.import_hash, '|' || m.from_ticker || '|', '|' || m.to_ticker || '|') AS moved
            FROM receipt_map m WHERE m.from_id = dividends.asset_id
        )
    )
WHERE asset_id IN (SELECT from_id FROM receipt_map);

DELETE FROM assets
WHERE id IN (SELECT from_id FROM receipt_map)
  AND NOT EXISTS (SELECT 1 FROM transactions t WHERE t.asset_id = assets.id)
  AND NOT EXISTS (SELECT 1 FROM dividends d WHERE d.asset_id = assets.id);

DROP TABLE receipt_map;
