-- One rule for lists and for opening a file: anything under a folder in Trash
-- counts as in Trash. Before, lists skipped it but opening by id still worked.
-- Also puts sub-folders and files that were left live under a trashed folder
-- into Trash with it (same time), so Trash and restore work for them.
CREATE OR REPLACE FUNCTION public.fh_level(p text[], role text, sys text, fld text, fid text, creator text, uid text)
 RETURNS integer
 LANGUAGE plpgsql
 STABLE
AS $function$
DECLARE
  lvl INT := 0;
  floor_lvl INT := 0;
  cur TEXT := fld;
  inh BOOLEAN := true;
  parent TEXT;
  depth INT := 0;
  gone TIMESTAMPTZ;
BEGIN
  IF role = 'admin' THEN RETURN 3; END IF;
  IF EXISTS (SELECT 1 FROM systems WHERE id = sys AND system_type = 'personal' AND owner_user_id = uid) THEN RETURN 3; END IF;
  IF fid IS NOT NULL AND creator IS NOT NULL AND creator = uid THEN floor_lvl := 2; END IF;
  IF fid IS NOT NULL THEN
    SELECT COALESCE(MAX(level), 0) INTO lvl FROM acl_entries
     WHERE resource_type = 'file' AND resource_id = fid::text AND principal = ANY(p)
       AND (expires_at IS NULL OR expires_at > now());
  END IF;
  WHILE cur IS NOT NULL AND depth < 64 LOOP
    lvl := GREATEST(lvl, COALESCE((SELECT MAX(level) FROM acl_entries
       WHERE resource_type = 'folder' AND resource_id = cur AND principal = ANY(p)
         AND (expires_at IS NULL OR expires_at > now())), 0));
    SELECT f.parent_id, f.inherit, f.deleted_at INTO parent, inh, gone FROM folders f WHERE f.id = cur;
    -- Under a folder in Trash: in Trash too, for everyone but admins (same as lists).
    IF gone IS NOT NULL AND role <> 'admin' THEN RETURN 0; END IF;
    IF NOT inh THEN RETURN GREATEST(lvl, floor_lvl); END IF;
    cur := parent;
    depth := depth + 1;
  END LOOP;
  IF EXISTS (SELECT 1 FROM acl_entries WHERE resource_type = 'basket' AND resource_id = sys) THEN
    lvl := GREATEST(lvl, COALESCE((SELECT MAX(level) FROM acl_entries
       WHERE resource_type = 'basket' AND resource_id = sys AND principal = ANY(p)
         AND (expires_at IS NULL OR expires_at > now())), 0));
  ELSE
    lvl := GREATEST(lvl, CASE role WHEN 'editor' THEN 2 WHEN 'viewer' THEN 1 ELSE 0 END);
  END IF;
  RETURN GREATEST(lvl, floor_lvl);
END $function$;

WITH RECURSIVE orphan(id, gone) AS (
  SELECT c.id, p.deleted_at FROM folders c JOIN folders p ON p.id = c.parent_id
   WHERE p.deleted_at IS NOT NULL AND c.deleted_at IS NULL
  UNION ALL
  SELECT c.id, o.gone FROM folders c JOIN orphan o ON c.parent_id = o.id WHERE c.deleted_at IS NULL)
UPDATE folders f SET deleted_at = o.gone FROM orphan o WHERE f.id = o.id;

UPDATE files fi SET deleted_at = fo.deleted_at
  FROM folders fo WHERE fo.id = fi.folder_id AND fo.deleted_at IS NOT NULL AND fi.deleted_at IS NULL;
