-- Providers start off (defence in depth: the API already defaults to off).
ALTER TABLE auth_providers ALTER COLUMN enabled SET DEFAULT false;
