INSERT INTO event_kinds (name) VALUES ('run_started'), ('run_ended');

CREATE UNIQUE INDEX run_boundary_once ON events(run_id, kind)
    WHERE kind IN ('run_started', 'run_ended');
