-- 0050 — A basket can show its own icon (a small PNG/JPEG, kept as a data URL) instead of its color square.
ALTER TABLE systems ADD COLUMN IF NOT EXISTS icon TEXT;
