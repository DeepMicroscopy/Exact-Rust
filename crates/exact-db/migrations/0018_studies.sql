-- Studies: a set of annotations of a team that participants review blind and give a class (consensus studies). Rust-only.
-- The items are snapshots (geometry and original type), so that editing or deleting the annotation does not change a running study.
CREATE TABLE IF NOT EXISTS exact_rust_study (
    id bigserial PRIMARY KEY,
    team_id bigint NOT NULL REFERENCES users_team (id) ON DELETE CASCADE,
    name text NOT NULL,
    description text NOT NULL DEFAULT '',
    -- the classes to choose from: [{key, name, color, type_id?}] in the order of the menu
    classes jsonb NOT NULL DEFAULT '[]',
    -- the field of view around an annotation, as a multiple of its size, and the smallest one (slide pixels)
    context_factor double precision NOT NULL DEFAULT 4,
    min_view_px integer NOT NULL DEFAULT 200,
    -- draft: being prepared, open: participants may answer, closed: answers are kept, nobody changes them
    status text NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'open', 'closed')),
    -- how the annotations were selected (for the record)
    selection jsonb NOT NULL DEFAULT '{}',
    creator_id bigint,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS exact_rust_study_item (
    id bigserial PRIMARY KEY,
    study_id bigint NOT NULL REFERENCES exact_rust_study (id) ON DELETE CASCADE,
    annotation_id bigint REFERENCES annotations_annotation (id) ON DELETE SET NULL,
    image_id bigint NOT NULL REFERENCES images_image (id) ON DELETE CASCADE,
    frame integer,
    original_type_id bigint,
    original_user_id bigint,
    vector_type integer NOT NULL DEFAULT 0,
    vector jsonb,
    -- the box around the annotation in slide pixels
    x_min double precision NOT NULL,
    y_min double precision NOT NULL,
    x_max double precision NOT NULL,
    y_max double precision NOT NULL
);
CREATE INDEX IF NOT EXISTS exact_rust_study_item_study ON exact_rust_study_item (study_id);
CREATE TABLE IF NOT EXISTS exact_rust_study_participant (
    study_id bigint NOT NULL REFERENCES exact_rust_study (id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users_user (id) ON DELETE CASCADE,
    -- every participant sees the items in an order of their own
    seed bigint NOT NULL DEFAULT (random() * 2147483647)::bigint,
    finished_at timestamptz,
    PRIMARY KEY (study_id, user_id)
);
CREATE TABLE IF NOT EXISTS exact_rust_study_vote (
    item_id bigint NOT NULL REFERENCES exact_rust_study_item (id) ON DELETE CASCADE,
    user_id bigint NOT NULL REFERENCES users_user (id) ON DELETE CASCADE,
    class_key text NOT NULL,
    answered_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (item_id, user_id)
);
