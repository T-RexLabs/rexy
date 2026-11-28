ALTER TABLE runs ADD COLUMN ready_at_ms INTEGER CHECK (ready_at_ms <= started_at_ms);
