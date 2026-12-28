-- Activity timestamps can arrive out of sequence.
CREATE INDEX session_event_activity ON events(session_id, at_ms);
CREATE INDEX session_inbox_activity ON inbox(session_id, arrived_at_ms);

-- The inbox ordinal is the rowid, so prompts within a session are in arrival order.
CREATE INDEX session_inbox_prompts ON inbox(session_id) WHERE kind = 'message';

-- Each recovery lookup seeks back from its own sequence boundary.
CREATE INDEX session_prompts ON events(session_id, sequence) WHERE kind = 'message';
CREATE INDEX session_responses ON events(session_id, sequence) WHERE kind = 'model_output';
CREATE INDEX session_run_states ON events(session_id, sequence)
    WHERE kind IN ('run_started', 'run_suspended', 'run_ended');

-- Workspace history reads the most recent eligible records across sessions.
CREATE INDEX history_event_time ON events(at_ms)
    WHERE kind IN ('message', 'model_output', 'verification');
