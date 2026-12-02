-- 0049 — A basket can file uploads into sub-folders named after field values
-- (the folder rule: an ordered list of field keys), and any basket can have the
-- fiscal-year layout (set from the Settings screen).
ALTER TABLE systems ADD COLUMN IF NOT EXISTS folder_rule TEXT[] NOT NULL DEFAULT '{}';
