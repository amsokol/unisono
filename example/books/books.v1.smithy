$version: "2.0"

namespace library.books.v1

use library.journal.v1#journaled
use unisono.calls.v1#Component
use unisono.calls.v1#Problem
use unisono.calls.v1#errorCode
use unisono.calls.v1#only
use unisono.signin.v1#SignedIn

/// The books of the library, and how many copies of each stand on the shelf.
@title("Books")
service Books with [Component, SignedIn] {
    version: "1"
    operations: [
        FindBooks
        GetBook
        TakeCopy
    ]
}

/// Finds books by a part of their title. Without one it gives all of them. Nobody has to sign
/// in for it.
@readonly
@optionalAuth
@http(method: "GET", uri: "/books")
operation FindBooks {
    input := {
        /// A part of the title, in small or capital letters.
        @httpQuery("title")
        @length(min: 1, max: 100)
        title: String
    }

    output := {
        /// The books that were found, by their titles.
        @required
        books: BookList
    }
}

/// Gives one book by its number.
@readonly
@http(method: "GET", uri: "/books/{id}")
operation GetBook {
    input := {
        /// The number of the book, as FindBooks gives it.
        @required
        @httpLabel
        id: BookId
    }

    output: Book

    errors: [
        BookNotFound
    ]
}

/// Takes a copy of the book off the shelf. Only the component that lends books does it.
@only("neighbours")
@journaled("COPY_TAKEN")
@http(method: "POST", uri: "/books/{id}/copies/taken")
operation TakeCopy {
    input := {
        /// The number of the book.
        @required
        @httpLabel
        id: BookId
    }

    output: Book

    errors: [
        BookNotFound
        NoCopyLeft
    ]
}

list BookList {
    member: Book
}

/// A book of the library.
structure Book {
    /// Its number.
    @required
    id: BookId

    /// Its title.
    @required
    title: String

    /// Who wrote it.
    @required
    author: String

    /// How many copies stand on the shelf.
    @required
    copies: Integer
}

@length(min: 1, max: 40)
@pattern("^[a-z0-9-]+$")
string BookId

/// The library has no book with this number.
@error("client")
@httpError(404)
@errorCode("BOOK_NOT_FOUND")
structure BookNotFound with [Problem] {}

/// All copies are lent.
@error("client")
@httpError(409)
@errorCode("NO_COPY_LEFT")
structure NoCopyLeft with [Problem] {}
