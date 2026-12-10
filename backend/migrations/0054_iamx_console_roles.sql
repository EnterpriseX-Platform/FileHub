-- 0054 — IAMX roles allowed to open the FileHub web console (empty = everyone signed in).
-- The API stays open to source systems; only the console pages are gated.
ALTER TABLE iamx_connector ADD COLUMN IF NOT EXISTS console_roles TEXT[] NOT NULL DEFAULT '{}';
