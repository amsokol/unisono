# Before you mend an error

An error can be the tip of an iceberg: what shows is small, and the cause lies in how the thing is built. Mended only where it shows, it comes back elsewhere.

**Name the cause first:** why the error was possible, not only where it shows. It goes into the message of the commit.

**Stop and ask the owner before you mend** when one of these is true:

- You cannot explain the cause.
- The fix needs a special case.
- It touches the interface of the library or of an extension, an option in `proto/`, or more than one part: the framework, MCP, a language.
- This place has been mended before. `git log` of the file tells.

Say what you see, what you think lies beneath it, and what you would do.
