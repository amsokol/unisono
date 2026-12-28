$version: "2.0"

// Who calls: a token of OAuth 2, given out by an issuer of OpenID Connect.
namespace unisono.signin.v1

use unisono.calls.v1#Problem
use unisono.calls.v1#errorCode

/// What a component has whose callers sign in: `service Books with [Component, SignedIn] { … }`.
/// An operation with `@optionalAuth` answers a stranger too.
@mixin
@httpBearerAuth
service SignedIn {
    errors: [
        SignInNeeded
        SignInUnavailable
    ]
}

/// No valid token came with the call. Sign in, and repeat it.
@error("client")
@httpError(401)
@errorCode("SIGN_IN_NEEDED")
structure SignInNeeded with [Problem] {}

/// Nobody can say now whether the token is valid, so nothing was done. Try again later.
@error("server")
@httpError(503)
@retryable
@errorCode("SIGN_IN_UNAVAILABLE")
structure SignInUnavailable with [Problem] {}
