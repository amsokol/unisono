# Where proto gets in the way

The contracts are in proto. Whether they are written in Smithy one day, and the proto is made from them, is decided by what has really happened, not by taste.

- **When proto makes you repeat something, go around something, or say less than the contract means,** add it to the table in [ROADMAP.md](../../ROADMAP.md#where-proto-gets-in-the-way) in the same change: what the contract wants to say, what had to be written, and how Smithy says it.
- **Only what has happened,** also in an application outside of this repository; that one is told without its name. One line for each kind of case: when it comes again, add where.
- **When something helps after all,** such as a rule that protovalidate can name, say so in the same line.
- **Never build a way around proto by yourself.** If it stops the work, tell the owner.
