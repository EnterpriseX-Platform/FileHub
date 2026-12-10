-- 0053 — IAMX connector: sign-in through IAMX (the portal's identity provider)
-- is set up in Admin › Connectors instead of environment variables, and each
-- person also gets the agencies they are responsible for in IAMX.
CREATE TABLE IF NOT EXISTS iamx_connector (
    id               INT PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    enabled          BOOLEAN NOT NULL DEFAULT true,
    issuer           TEXT NOT NULL DEFAULT '',
    jwks_url         TEXT NOT NULL DEFAULT '',
    allowed_clients  TEXT[] NOT NULL DEFAULT '{}',
    admin_roles      TEXT[] NOT NULL DEFAULT '{}',
    trust_gateway    BOOLEAN NOT NULL DEFAULT true,
    permissions_url  TEXT NOT NULL DEFAULT '',
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- Agencies a person may work for besides their own (from IAMX data access), refreshed at sign-in.
ALTER TABLE users ADD COLUMN IF NOT EXISTS scope_org_ids TEXT[] NOT NULL DEFAULT '{}';
ALTER TABLE users ADD COLUMN IF NOT EXISTS scope_checked_at TIMESTAMPTZ;
