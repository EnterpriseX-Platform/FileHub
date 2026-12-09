-- 0052 — A basket's fiscal-year layout can do without the Support group folder.
ALTER TABLE layout_settings ADD COLUMN IF NOT EXISTS support_enabled BOOLEAN NOT NULL DEFAULT true;
