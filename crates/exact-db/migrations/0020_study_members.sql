-- A study item can stand for the annotations of several experts that mark the same thing (matched by intersection over union):
-- [{annotation, user, type}]. Older items stand for their one annotation.
ALTER TABLE exact_rust_study_item ADD COLUMN IF NOT EXISTS members jsonb NOT NULL DEFAULT '[]';
UPDATE exact_rust_study_item SET members = jsonb_build_array(jsonb_build_object('annotation', annotation_id, 'user', original_user_id, 'type', original_type_id))
 WHERE members = '[]'::jsonb AND annotation_id IS NOT NULL;
