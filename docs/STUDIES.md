# Studies (consensus on annotations)

A **study** bundles annotations of a team so that several participants can review them blind and give each one a class. Consensus is
evaluated afterwards from the stored answers.

## Preparing (Administration → Studies, team admins and site admins)

1. **Annotations**: choose image sets of the team, the annotation types to include and optionally a random sample. Segmentations and
   annotations without a position are left out. The annotations are *copied* into the study (position and original type), so later edits
   or deletions do not change a running study.
2. **Classes**: the choices of the participants (2 to 12), typically taken from the annotation types, plus e.g. "Not assessable".
3. **Context**: the field of view around each annotation, as a multiple of its size (2×, 4×, 8×, 16×) with a minimum in slide pixels. The
   view is always centred on the annotation and fitted to it.
4. **Participants**: members of the team. A study starts as a draft; **Open** makes it visible to them, **Close** keeps the answers and stops
   changes.

## Taking part (Studies in the top bar)

One annotation after the other is shown by a dashed frame with a popup of the classes beside it (keys 1 to 9). The first answer moves on;
changing an answer stays. Back and forth (arrow keys, the strip at the bottom, "Next open", N) is free until the study is closed. At the
end a summary offers to review or to finish. The order is shuffled per participant.

**Blind** means: the pages and the API of a study give a participant the position of the annotation and the answer they gave, nothing else
(no class, author, id, or neighbouring annotations). Participants are team members, so they can still look at the annotations of the team
elsewhere in EXACT; the study does not hide those.

## Answers

`GET /api/v2/studies/{id}/votes` (or the CSV download in the administration): one row per annotation with the original type and the class
of every participant.

API: see the header of `crates/exact-api/src/v2/studies.rs`. The tables are `exact_rust_study*` (migration 0018, run
`exact-cli migrate` after updating).
