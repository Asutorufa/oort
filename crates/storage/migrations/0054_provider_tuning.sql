-- More provider defaults (top_p, prompt cache lifetime, service tier) as one JSON object.
-- NULL: none of them set, so existing providers keep their behaviour.
ALTER TABLE providers ADD COLUMN defaults_tuning_json TEXT;
