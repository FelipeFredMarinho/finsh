-- Where an asset's class came from: GUESS (ticker suffix), DETECTED (B3 listing via Yahoo)
-- or USER. Detection never overrides a class the user chose.
ALTER TABLE assets ADD COLUMN class_source TEXT NOT NULL DEFAULT 'GUESS';
