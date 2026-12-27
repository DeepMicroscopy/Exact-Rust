-- Viewer plugins of a team: JavaScript that team admins provide and that runs sandboxed in the viewer (docs/ui-plugins.md).
-- Rust-only tables; the rows go with the team and the user.
CREATE TABLE IF NOT EXISTS exact_rust_ui_plugin (
    id            bigserial PRIMARY KEY,
    team_id       bigint NOT NULL REFERENCES users_team (id) ON DELETE CASCADE,
    key           text NOT NULL,
    name          text NOT NULL,
    version       text NOT NULL,
    description   text NOT NULL DEFAULT '',
    manifest      jsonb NOT NULL,
    code          text NOT NULL,
    sha256        text NOT NULL,
    enabled       boolean NOT NULL DEFAULT true,
    team_settings jsonb NOT NULL DEFAULT '{}',
    created_by    bigint REFERENCES users_user (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    UNIQUE (team_id, key)
);
CREATE TABLE IF NOT EXISTS exact_rust_ui_plugin_user (
    plugin_id   bigint NOT NULL REFERENCES exact_rust_ui_plugin (id) ON DELETE CASCADE,
    user_id     bigint NOT NULL REFERENCES users_user (id) ON DELETE CASCADE,
    enabled     boolean NOT NULL DEFAULT true,
    settings    jsonb NOT NULL DEFAULT '{}',
    consent_sha text,
    PRIMARY KEY (plugin_id, user_id)
);
