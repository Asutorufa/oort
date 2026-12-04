-- What the ACP agent last reported of the session's context window and cost (`usage_update`):
-- `{"used": 53000, "size": 200000, "cost": {"amount": 0.12, "currency": "USD"}}`.
ALTER TABLE sessions ADD COLUMN acp_usage TEXT;
