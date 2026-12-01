-- 0048 — A file's origin stays read-only, with one exception: a reference number
-- that was empty at upload may be filled in once (the source system only gets its
-- number when the record is first saved, after the files were already attached).
CREATE OR REPLACE FUNCTION fh_file_origin_readonly() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF COALESCE(OLD.ref_no, '') = ''
       AND COALESCE(NEW.ref_no, '') <> ''
       AND (to_jsonb(NEW) - 'ref_no') = (to_jsonb(OLD) - 'ref_no') THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'file origin is read-only';
END $$;
