ALTER TABLE model_turns ADD COLUMN suppressed INTEGER NOT NULL DEFAULT 0 CHECK (suppressed IN (0, 1));

CREATE INDEX suppressed_model_outputs ON model_turns(session_id, output_sequence) WHERE suppressed = 1;
