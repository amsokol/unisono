# The gate before a commit

Never create a commit until `mise run gate` has exited 0 on **this working tree** in this session.

- The gate holds every check, and nothing else looks at a commit: GitHub runs the same command, and `mise run test` on every other system, only for a release. A new check goes into the gate.
- If it fails, mend the cause and run it again. Do not commit a red tree, and do not skip the gate for a change of documents or settings only.
- Never weaken a check to get through: no `allow`, no exception in a list, no test taken out. If a check stands in the way, ask the owner.
- A green gate is no review: [review-before-commit.md](review-before-commit.md) says when one is needed.
