use super::*;
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for WaitForBookRequest {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if self.book_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(1i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.book_id.is_some() {
            if let Some(v) = self.book_id.as_deref() {
                {
                    #[allow(
                        unused_imports,
                        reason = "closed enums need the Enumeration trait"
                    )]
                    use ::buffa::Enumeration as _;
                    if (::core::convert::AsRef::<
                        str,
                    >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                        .chars()
                        .count() < 1usize
                    {
                        violations
                            .push(::protovalidate_buffa::Violation {
                                field: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(1i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                        Some(::protovalidate_buffa::FieldType::String), key_type :
                                        None, value_type : None, subscript : None, },
                                    ],
                                },
                                rule: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(14i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Message), key_type :
                                        None, value_type : None, subscript : None, },
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(2i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("min_len")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                        None, value_type : None, subscript : None, }
                                    ],
                                },
                                rule_id: ::std::borrow::Cow::Borrowed("string.min_len"),
                                message: ::std::borrow::Cow::Owned(
                                    ::std::format!(
                                        "value length must be at least {} characters", 1usize
                                    ),
                                ),
                                for_key: false,
                            });
                    }
                    if (::core::convert::AsRef::<
                        str,
                    >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                        .chars()
                        .count() > 40usize
                    {
                        violations
                            .push(::protovalidate_buffa::Violation {
                                field: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(1i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                        Some(::protovalidate_buffa::FieldType::String), key_type :
                                        None, value_type : None, subscript : None, },
                                    ],
                                },
                                rule: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(14i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Message), key_type :
                                        None, value_type : None, subscript : None, },
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(3i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("max_len")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                        None, value_type : None, subscript : None, }
                                    ],
                                },
                                rule_id: ::std::borrow::Cow::Borrowed("string.max_len"),
                                message: ::std::borrow::Cow::Owned(
                                    ::std::format!(
                                        "value length must be at most {} characters", 40usize
                                    ),
                                ),
                                for_key: false,
                            });
                    }
                    {
                        static RE_PATTERN: ::std::sync::OnceLock<
                            ::protovalidate_buffa::regex::Regex,
                        > = ::std::sync::OnceLock::new();
                        let re = RE_PATTERN
                            .get_or_init(|| {
                                ::protovalidate_buffa::regex::Regex::new("^[a-z0-9-]+$")
                                    .expect("the generator compiled this pattern")
                            });
                        if !re
                            .is_match(
                                ::core::convert::AsRef::<
                                    str,
                                >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))),
                            )
                        {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(1i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                            Some(::protovalidate_buffa::FieldType::String), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(14i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(6i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("pattern")), field_type :
                                            Some(::protovalidate_buffa::FieldType::String), key_type :
                                            None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("string.pattern"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value must match pattern /{}/", "^[a-z0-9-]+$"
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                }
            }
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for __buffa::view::WaitForBookRequestView<'_> {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if self.book_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(1i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.book_id.is_some() {
            if let Some(v) = self.book_id.as_deref() {
                {
                    #[allow(
                        unused_imports,
                        reason = "closed enums need the Enumeration trait"
                    )]
                    use ::buffa::Enumeration as _;
                    if (::core::convert::AsRef::<
                        str,
                    >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                        .chars()
                        .count() < 1usize
                    {
                        violations
                            .push(::protovalidate_buffa::Violation {
                                field: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(1i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                        Some(::protovalidate_buffa::FieldType::String), key_type :
                                        None, value_type : None, subscript : None, },
                                    ],
                                },
                                rule: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(14i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Message), key_type :
                                        None, value_type : None, subscript : None, },
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(2i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("min_len")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                        None, value_type : None, subscript : None, }
                                    ],
                                },
                                rule_id: ::std::borrow::Cow::Borrowed("string.min_len"),
                                message: ::std::borrow::Cow::Owned(
                                    ::std::format!(
                                        "value length must be at least {} characters", 1usize
                                    ),
                                ),
                                for_key: false,
                            });
                    }
                    if (::core::convert::AsRef::<
                        str,
                    >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                        .chars()
                        .count() > 40usize
                    {
                        violations
                            .push(::protovalidate_buffa::Violation {
                                field: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(1i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                        Some(::protovalidate_buffa::FieldType::String), key_type :
                                        None, value_type : None, subscript : None, },
                                    ],
                                },
                                rule: ::protovalidate_buffa::FieldPath {
                                    elements: ::std::vec![
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(14i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Message), key_type :
                                        None, value_type : None, subscript : None, },
                                        ::protovalidate_buffa::FieldPathElement { field_number :
                                        Some(3i32), field_name :
                                        Some(::std::borrow::Cow::Borrowed("max_len")), field_type :
                                        Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                        None, value_type : None, subscript : None, }
                                    ],
                                },
                                rule_id: ::std::borrow::Cow::Borrowed("string.max_len"),
                                message: ::std::borrow::Cow::Owned(
                                    ::std::format!(
                                        "value length must be at most {} characters", 40usize
                                    ),
                                ),
                                for_key: false,
                            });
                    }
                    {
                        static RE_PATTERN: ::std::sync::OnceLock<
                            ::protovalidate_buffa::regex::Regex,
                        > = ::std::sync::OnceLock::new();
                        let re = RE_PATTERN
                            .get_or_init(|| {
                                ::protovalidate_buffa::regex::Regex::new("^[a-z0-9-]+$")
                                    .expect("the generator compiled this pattern")
                            });
                        if !re
                            .is_match(
                                ::core::convert::AsRef::<
                                    str,
                                >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))),
                            )
                        {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(1i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                                            Some(::protovalidate_buffa::FieldType::String), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(14i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(6i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("pattern")), field_type :
                                            Some(::protovalidate_buffa::FieldType::String), key_type :
                                            None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("string.pattern"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value must match pattern /{}/", "^[a-z0-9-]+$"
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                }
            }
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
impl ::protovalidate_buffa::Validate for WaitForBookResponse {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        ::core::result::Result::Ok(())
    }
}
impl ::protovalidate_buffa::Validate for __buffa::view::WaitForBookResponseView<'_> {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        ::core::result::Result::Ok(())
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for ListLettersRequest {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if let Some(v) = self.after.as_deref() {
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                if (::core::convert::AsRef::<
                    str,
                >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                    .chars()
                    .count() > 40usize
                {
                    violations
                        .push(::protovalidate_buffa::Violation {
                            field: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(1i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("after")), field_type :
                                    Some(::protovalidate_buffa::FieldType::String), key_type :
                                    None, value_type : None, subscript : None, },
                                ],
                            },
                            rule: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(14i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                    None, value_type : None, subscript : None, },
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(3i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("max_len")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                    None, value_type : None, subscript : None, }
                                ],
                            },
                            rule_id: ::std::borrow::Cow::Borrowed("string.max_len"),
                            message: ::std::borrow::Cow::Owned(
                                ::std::format!(
                                    "value length must be at most {} characters", 40usize
                                ),
                            ),
                            for_key: false,
                        });
                }
            }
        }
        if let Some(v) = self.limit {
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                #[allow(
                    unused_comparisons,
                    reason = "schema bounds may coincide with type limits"
                )]
                if !(((v)) >= 1i32 && ((v)) <= 100i32) {
                    violations
                        .push(::protovalidate_buffa::Violation {
                            field: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(2i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("limit")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                    None, value_type : None, subscript : None, },
                                ],
                            },
                            rule: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(3i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("int32")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                    None, value_type : None, subscript : None, },
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(5i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("gte")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                    None, value_type : None, subscript : None, }
                                ],
                            },
                            rule_id: ::std::borrow::Cow::Borrowed("int32.gte_lte"),
                            message: ::std::borrow::Cow::Borrowed(
                                "value must satisfy int32.gte_lte",
                            ),
                            for_key: false,
                        });
                }
            }
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for __buffa::view::ListLettersRequestView<'_> {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if let Some(v) = self.after.as_deref() {
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                if (::core::convert::AsRef::<
                    str,
                >::as_ref(&(::core::convert::AsRef::<str>::as_ref(&(v)))))
                    .chars()
                    .count() > 40usize
                {
                    violations
                        .push(::protovalidate_buffa::Violation {
                            field: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(1i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("after")), field_type :
                                    Some(::protovalidate_buffa::FieldType::String), key_type :
                                    None, value_type : None, subscript : None, },
                                ],
                            },
                            rule: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(14i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("string")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                    None, value_type : None, subscript : None, },
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(3i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("max_len")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Uint64), key_type :
                                    None, value_type : None, subscript : None, }
                                ],
                            },
                            rule_id: ::std::borrow::Cow::Borrowed("string.max_len"),
                            message: ::std::borrow::Cow::Owned(
                                ::std::format!(
                                    "value length must be at most {} characters", 40usize
                                ),
                            ),
                            for_key: false,
                        });
                }
            }
        }
        if let Some(v) = self.limit {
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                #[allow(
                    unused_comparisons,
                    reason = "schema bounds may coincide with type limits"
                )]
                if !(((v)) >= 1i32 && ((v)) <= 100i32) {
                    violations
                        .push(::protovalidate_buffa::Violation {
                            field: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(2i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("limit")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                    None, value_type : None, subscript : None, },
                                ],
                            },
                            rule: ::protovalidate_buffa::FieldPath {
                                elements: ::std::vec![
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(3i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("int32")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                    None, value_type : None, subscript : None, },
                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                    Some(5i32), field_name :
                                    Some(::std::borrow::Cow::Borrowed("gte")), field_type :
                                    Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                    None, value_type : None, subscript : None, }
                                ],
                            },
                            rule_id: ::std::borrow::Cow::Borrowed("int32.gte_lte"),
                            message: ::std::borrow::Cow::Borrowed(
                                "value must satisfy int32.gte_lte",
                            ),
                            for_key: false,
                        });
                }
            }
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for ListLettersResponse {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        for (idx, elem) in self.events.iter().enumerate() {
            if violations.len() >= ::protovalidate_buffa::__private::MAX_VIOLATIONS {
                break;
            }
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                if let Err(sub) = (elem).validate() {
                    if sub.compile_error.is_some() || sub.runtime_error.is_some() {
                        return Err(sub);
                    }
                    violations
                        .extend(
                            sub
                                .violations
                                .into_iter()
                                .map(|mut v| {
                                    v.field
                                        .elements
                                        .splice(
                                            0..0,
                                            (::protovalidate_buffa::FieldPath {
                                                elements: ::std::vec![
                                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                                    Some(1i32), field_name :
                                                    Some(::std::borrow::Cow::Borrowed("events")), field_type :
                                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                                    None, value_type : None, subscript :
                                                    Some(::protovalidate_buffa::Subscript::Index(idx as u64)),
                                                    },
                                                ],
                                            })
                                                .elements,
                                        );
                                    v
                                }),
                        );
                }
            }
        }
        if self.mark.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(2i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("mark")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for __buffa::view::ListLettersResponseView<'_> {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        for (idx, elem) in self.events.iter().enumerate() {
            if violations.len() >= ::protovalidate_buffa::__private::MAX_VIOLATIONS {
                break;
            }
            {
                #[allow(
                    unused_imports,
                    reason = "closed enums need the Enumeration trait"
                )]
                use ::buffa::Enumeration as _;
                if let Err(sub) = (elem).validate() {
                    if sub.compile_error.is_some() || sub.runtime_error.is_some() {
                        return Err(sub);
                    }
                    violations
                        .extend(
                            sub
                                .violations
                                .into_iter()
                                .map(|mut v| {
                                    v.field
                                        .elements
                                        .splice(
                                            0..0,
                                            (::protovalidate_buffa::FieldPath {
                                                elements: ::std::vec![
                                                    ::protovalidate_buffa::FieldPathElement { field_number :
                                                    Some(1i32), field_name :
                                                    Some(::std::borrow::Cow::Borrowed("events")), field_type :
                                                    Some(::protovalidate_buffa::FieldType::Message), key_type :
                                                    None, value_type : None, subscript :
                                                    Some(::protovalidate_buffa::Subscript::Index(idx as u64)),
                                                    },
                                                ],
                                            })
                                                .elements,
                                        );
                                    v
                                }),
                        );
                }
            }
        }
        if self.mark.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(2i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("mark")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for Letter {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if self.event_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(1i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("event_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if !self.happened_at.is_set() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(2i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("happened_at")), field_type
                            : Some(::protovalidate_buffa::FieldType::Message), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.subject.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(3i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.subject.is_some() {
            if let Some(v) = self.subject {
                {
                    #[allow(
                        unused_imports,
                        reason = "closed enums need the Enumeration trait"
                    )]
                    use ::buffa::Enumeration as _;
                    {
                        let raw_val: i32 = (v).to_i32();
                        if <library::letters::v1::Subject as ::buffa::Enumeration>::from_i32(
                                raw_val,
                            )
                            .is_none()
                        {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(3i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(16i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("enum")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(2i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("defined_only")),
                                            field_type : Some(::protovalidate_buffa::FieldType::Bool),
                                            key_type : None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("enum.defined_only"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value {} is not a defined enum value", raw_val
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                    {
                        const DISALLOWED: &[i32] = &[0i32];
                        let raw_val: i32 = (v).to_i32();
                        if DISALLOWED.contains(&raw_val) {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(3i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(16i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("enum")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(4i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("not_in")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                            None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("enum.not_in"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value {} must not be in {:?}", raw_val, DISALLOWED
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                }
            }
        }
        if self.book_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(4i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.title.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(5i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("title")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
#[allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_parens,
    dead_code,
    unreachable_patterns,
    reason = "protovalidate-buffa generated validators — codegen emits uniform scaffolding regardless of which rules apply"
)]
impl ::protovalidate_buffa::Validate for __buffa::view::LetterView<'_> {
    fn validate(
        &self,
    ) -> ::core::result::Result<(), ::protovalidate_buffa::ValidationError> {
        let mut violations: ::std::vec::Vec<::protovalidate_buffa::Violation> = ::std::vec::Vec::new();
        if self.event_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(1i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("event_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if !self.happened_at.is_set() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(2i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("happened_at")), field_type
                            : Some(::protovalidate_buffa::FieldType::Message), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.subject.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(3i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.subject.is_some() {
            if let Some(v) = self.subject {
                {
                    #[allow(
                        unused_imports,
                        reason = "closed enums need the Enumeration trait"
                    )]
                    use ::buffa::Enumeration as _;
                    {
                        let raw_val: i32 = (v).to_i32();
                        if <library::letters::v1::Subject as ::buffa::Enumeration>::from_i32(
                                raw_val,
                            )
                            .is_none()
                        {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(3i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(16i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("enum")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(2i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("defined_only")),
                                            field_type : Some(::protovalidate_buffa::FieldType::Bool),
                                            key_type : None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("enum.defined_only"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value {} is not a defined enum value", raw_val
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                    {
                        const DISALLOWED: &[i32] = &[0i32];
                        let raw_val: i32 = (v).to_i32();
                        if DISALLOWED.contains(&raw_val) {
                            violations
                                .push(::protovalidate_buffa::Violation {
                                    field: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(3i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("subject")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Enum), key_type :
                                            None, value_type : None, subscript : None, },
                                        ],
                                    },
                                    rule: ::protovalidate_buffa::FieldPath {
                                        elements: ::std::vec![
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(16i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("enum")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Message), key_type :
                                            None, value_type : None, subscript : None, },
                                            ::protovalidate_buffa::FieldPathElement { field_number :
                                            Some(4i32), field_name :
                                            Some(::std::borrow::Cow::Borrowed("not_in")), field_type :
                                            Some(::protovalidate_buffa::FieldType::Int32), key_type :
                                            None, value_type : None, subscript : None, }
                                        ],
                                    },
                                    rule_id: ::std::borrow::Cow::Borrowed("enum.not_in"),
                                    message: ::std::borrow::Cow::Owned(
                                        ::std::format!(
                                            "value {} must not be in {:?}", raw_val, DISALLOWED
                                        ),
                                    ),
                                    for_key: false,
                                });
                        }
                    }
                }
            }
        }
        if self.book_id.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(4i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("book_id")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        if self.title.is_none() {
            violations
                .push(::protovalidate_buffa::Violation {
                    field: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(5i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("title")), field_type :
                            Some(::protovalidate_buffa::FieldType::String), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule: ::protovalidate_buffa::FieldPath {
                        elements: ::std::vec![
                            ::protovalidate_buffa::FieldPathElement { field_number :
                            Some(25i32), field_name :
                            Some(::std::borrow::Cow::Borrowed("required")), field_type :
                            Some(::protovalidate_buffa::FieldType::Bool), key_type :
                            None, value_type : None, subscript : None, },
                        ],
                    },
                    rule_id: ::std::borrow::Cow::Borrowed("required"),
                    message: ::std::borrow::Cow::Borrowed("value is required"),
                    for_key: false,
                });
        }
        ::protovalidate_buffa::__private::validation_result(violations)
    }
}
