-- As in 0902, but the name of the table is in a variable: `TG_TABLE_NAME` itself
-- has another collation than the index, which PostgreSQL then cannot use.
CREATE OR REPLACE FUNCTION pi_delete_owned() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    owner text := TG_TABLE_NAME;
BEGIN
    DELETE FROM pi_values v
          USING deleted d
          WHERE v.owner_table = owner AND v.owner_id = d.id::text;
    RETURN NULL;
END
$$;
