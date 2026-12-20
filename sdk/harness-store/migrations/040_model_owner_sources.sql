-- Existing requests have no recorded attribution; do not reconstruct it.
ALTER TABLE model_turns ADD COLUMN owner_source INTEGER;
ALTER TABLE goals ADD COLUMN owner_source INTEGER;
