$version: "2.0"

namespace library.loans.v1

use library.journal.v1#journaled
use unisono.calls.v1#Component
use unisono.calls.v1#Problem
use unisono.calls.v1#errorCode
use unisono.signin.v1#SignedIn

/// Who has which book of the library, and until when.
@title("Loans")
service Loans with [Component, SignedIn] {
    version: "1"
    operations: [
        LendBook
        ListLoans
    ]
}

/// Lends a book to whoever calls.
@journaled("BOOK_LENT")
@http(method: "POST", uri: "/loans", code: 201)
operation LendBook {
    input := {
        /// The number of the book.
        @required
        @length(min: 1, max: 40)
        @pattern("^[a-z0-9-]+$")
        bookId: String

        /// For how many days.
        @range(min: 1, max: 30)
        days: Integer = 14
    }

    output: Loan

    errors: [
        BookNotThere
    ]
}

/// The books that whoever calls has now.
@readonly
@http(method: "GET", uri: "/loans")
operation ListLoans {
    input := {}

    output := {
        /// The loans, the oldest first.
        @required
        loans: LoanList
    }
}

list LoanList {
    member: Loan
}

/// A book that is lent.
structure Loan {
    /// The number of the book.
    @required
    bookId: String

    /// Its title.
    @required
    title: String

    /// When it has to be back.
    @required
    @timestampFormat("date-time")
    due: Timestamp
}

/// The library does not have the book, or all its copies are lent.
@error("client")
@httpError(409)
@errorCode("BOOK_NOT_THERE")
structure BookNotThere with [Problem] {}
