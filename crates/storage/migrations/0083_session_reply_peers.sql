-- Who a session may answer with `send_message` beyond its own project scope (#320):
-- `peer_session_id` wrote to (or created) `target_session_id`, so the target may write back.
CREATE TABLE session_reply_peers (
    target_session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    peer_session_id   TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    updated_at        INTEGER NOT NULL,
    PRIMARY KEY (target_session_id, peer_session_id)
);
-- Deleting a session looks its rows up by either side.
CREATE INDEX idx_session_reply_peers_peer ON session_reply_peers (peer_session_id);
