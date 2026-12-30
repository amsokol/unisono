# Versions of dependencies

Take the **newest release that is at least 2 days old**: of crates, tools, actions of GitHub and anything else that is downloaded by version. A forged release, or one from a stolen account, is usually found within days.

- **Tools:** `mise.toml` says `latest`, `minimum_release_age` keeps young releases out, `mise.lock` holds the exact version, with a checksum for each system the tool is made for; that of Rust is left to rustup, which brings it, and a tool that is a crate is built from its source, whose checksum the registry has. After a change of `mise.toml` run `mise lock`. mise does not hold back a version that is written out exactly: check its age yourself.
- **Crates:** Cargo refuses young releases itself, by `.cargo/config.toml`. Never lower the number and never override it. It lets a release pass whose time the registry does not tell, so read `git diff Cargo.lock` after every update.
- **Go modules:** Go knows no such rule, so look at the time of each new version before you take it: `go list -m -f '{{.Time}}' <module>@<version>`. They come from proxy.golang.org alone.
- **buf** takes nothing by itself: no `deps`, no `remote`, no `buf.lock`. Protos and plugins of others come through mise.
- **Where a version stands:** in `Cargo.toml`, `go.mod` or `mise.toml` at the root, and nowhere else. A crate says `workspace = true`.
- **Actions of GitHub:** the full hash of the commit, with the version in a comment. mise in the workflow has its version and its checksum.
- **If the newest allowed versions do not work together,** say so and let the owner decide.

A new crate or module is a choice too: take one only if it saves more than it costs, and only under a licence that is allowed: for crates in `deny.toml`, for Go in the task `deny:go` and, one module at a time, in `osv-scanner.toml`. Another licence is the owner's decision.

## A fix of a vulnerability does not wait

It may be taken inside the 2 days when `mise run deny:rust` or `deny:go` fails on the vulnerability, or its advisory is about the way we use the tool, and no older release has the fix. First check, and tell the owner what you checked:

1. An advisory of RustSec, of Go, of GitHub or of the project itself names the vulnerability and this release.
2. The release is of the project we depend on, not of a fork or of a name that looks like it.
3. The difference from the version we have is what the fix needs: no new dependency, no new access to the network, no code that nobody can read.

If one of these fails, do not take it. Take only that one release, and write down next to it why it is so young.
