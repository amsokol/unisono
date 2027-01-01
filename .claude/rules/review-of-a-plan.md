# The review of a plan

Before a commit a reviewer finds mistakes in how a thing is done. A wrong decision comes out months later, when much stands on it. So a decision that is hard to take back is looked at by fresh eyes **before** there is code.

**When:** the plan decides the interface of the library or of an extension, an option in `proto/`, the form of what is generated or a technology that the rest stands on, and to change it later would be dear. For anything else the review before the commit is enough, because this one costs time.

1. The plan itself says what it costs if we are wrong, and how we would get out.
2. Start one reviewer: a subagent with a context of its own, not a fork. This rule is the owner's leave for one. Give it the plan and the documents that it touches, and none of your own explanations or doubts. It changes nothing. It looks for what is wrong with the decision, not with the words.
3. Check each finding yourself and mend the plan.
4. The owner gets the plan together with what the review found, also what you turned down and why, and decides.
