-- Alerts for API keys that are about to expire while still in use, or that something
-- keeps presenting after they expired or were revoked. A rejected request is recorded
-- against the key it names (matched by secret hash); the secret itself is never stored.
-- The *_notified_at columns record when the hosted cloud last emailed the owner.
ALTER TABLE workspace_api_keys
    ADD COLUMN rejected_at timestamptz,
    ADD COLUMN rejected_count bigint NOT NULL DEFAULT 0,
    ADD COLUMN expiry_notified_at timestamptz,
    ADD COLUMN rejection_notified_at timestamptz;
CREATE INDEX workspace_api_keys_alerts ON workspace_api_keys(expires_at)
    WHERE revoked_at IS NULL AND expires_at IS NOT NULL;
CREATE INDEX workspace_api_keys_rejected ON workspace_api_keys(rejected_at)
    WHERE rejected_at IS NOT NULL;
