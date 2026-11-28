ALTER TABLE model_turns ADD COLUMN response_duration_ms INTEGER CHECK (response_duration_ms > 0);

CREATE INDEX model_turns_by_response ON model_turns(session_id, output_sequence)
WHERE output_sequence IS NOT NULL;
