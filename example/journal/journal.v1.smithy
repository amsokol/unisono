$version: "2.0"

// The journal of the library: an extension of its own, which the framework knows nothing of.
namespace library.journal.v1

/// Every call of the operation is written into the journal under this name, a refused one too.
@trait(selector: "operation")
@pattern("^[A-Z][A-Z_]+$")
string journaled
