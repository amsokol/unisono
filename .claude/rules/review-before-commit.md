# The review before a commit

Whoever wrote the code repeats their own blind spots, and green tests do not show them. A change that matters is read by fresh eyes **before** its commit.

**When:** the change touches the interface of the library or of an extension, an option in `proto/`, sign-in, MCP, the form of what is generated, or what is refused, or it has more than 500 new lines of code, tests and generated files not counted. For anything else the gate is enough.

1. Bring the gate to green. Do not commit.
2. Start one reviewer, a subagent with a context of its own. This rule is the owner's leave for one; more only when the owner says so. Give it the plan, the change and these rules, and none of your explanations or doubts. It changes nothing in the repository.
3. Check each finding yourself. A real one is first shown by a test that fails, then mended. Tell the owner of each one you turn down, and why.
4. Run the gate again. Commit when the owner says so. The message says what came of the review: `Review: 9 found, 8 fixed, 1 turned down`. What is put off counts as turned down. When one review covers several commits, the line stands in the last.
