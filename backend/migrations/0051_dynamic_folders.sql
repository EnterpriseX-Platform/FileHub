-- 0051 — Dynamic folders: a basket can be browsed as a folder tree built from
-- values on its files (year, agency, source system, stage, screen, or any field),
-- in the order set here. Nothing is moved; changing the order regroups at once.
ALTER TABLE systems ADD COLUMN IF NOT EXISTS dynamic_folders TEXT[] NOT NULL DEFAULT '{}';
