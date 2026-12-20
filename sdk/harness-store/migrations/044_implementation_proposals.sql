CREATE TABLE implementation_proposals (
    result_inbox INTEGER PRIMARY KEY NOT NULL REFERENCES child_results(inbox_ordinal),
    payload_digest TEXT NOT NULL REFERENCES payload_records(digest)
) STRICT;
