-- Program reads retain the model turn's authority and their own audit events.
ALTER TABLE actions ADD COLUMN program_parent TEXT REFERENCES actions(id)
    CHECK (program_parent IS NULL OR turn_input_sequence IS NOT NULL);
CREATE INDEX program_reads ON actions(program_parent) WHERE program_parent IS NOT NULL;
