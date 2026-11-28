ALTER TABLE session_models ADD COLUMN retry_input_sequence INTEGER CHECK (retry_input_sequence > 0);
INSERT INTO event_kinds (name) VALUES ('model_replaced');
