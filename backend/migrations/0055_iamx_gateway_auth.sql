-- 0055 — Ask the portal gateway who a browser is (its sign-in check endpoint), so
-- people signed in to the portal use FileHub even when /filehub is not routed
-- through the gateway (share links, upload links and API keys stay public).
ALTER TABLE iamx_connector ADD COLUMN IF NOT EXISTS gateway_auth_url TEXT NOT NULL DEFAULT '';
