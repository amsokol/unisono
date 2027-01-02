//! A program whose parts do not fit does not start.

#[cfg(test)]
mod start {
    use std::{
        convert::Infallible,
        env::{self, temp_dir},
        process::{self, Command, Output},
        sync::Arc,
        time::Duration,
    };

    use books::Shelf;
    use buffa::{Message as _, MessageField, UnknownField, UnknownFieldData, UnknownFields};
    use buffa_descriptor::generated::descriptor::{FileDescriptorProto, FileDescriptorSet};
    use http::Uri;
    use journal::Journal;
    use serde_json::Value;
    use unisono::{Contract, Extension, InputCheck, Program, Publisher, StartError};
    use unisono_auth::{Auth, Settings};
    use unisono_authz::Authz;

    const CONTRACTS: [Contract; 2] = [books_api::CONTRACT, loans_api::CONTRACT];

    fn auth() -> Arc<dyn Extension> {
        let mcp = Uri::from_static("http://library.test/mcp");
        let settings = Settings::new("http://issuer.test", "library", mcp);
        Arc::new(Auth::new(&settings).unwrap())
    }

    async fn journal() -> Arc<dyn Extension> {
        let name = format!("unisono-start-{}.jsonl", process::id());
        Arc::new(Journal::open(&temp_dir().join(name)).await.unwrap())
    }

    /// Everybody may do everything.
    fn authz() -> Arc<dyn Extension> {
        Arc::new(Authz::by(async |asked| {
            Ok::<_, Infallible>(asked.permissions)
        }))
    }

    /// With the check of the input and the rights, which the contracts here need.
    fn program(
        contracts: &[Contract],
        mut extensions: Vec<Arc<dyn Extension>>,
    ) -> Result<Program, StartError> {
        extensions.extend([Arc::new(InputCheck) as Arc<dyn Extension>, authz()]);
        Program::new("library", "0.0.0", contracts, extensions)
    }

    fn why<Whatever>(started: Result<Whatever, StartError>) -> String {
        started.err().unwrap().to_string()
    }

    #[tokio::test]
    async fn an_option_that_no_extension_carries_out() {
        program(&CONTRACTS, vec![journal().await, auth()])
            .expect("the control: nothing is missing");
        let without_journal = program(&CONTRACTS, vec![auth()]);
        assert_eq!(
            why(without_journal),
            "/library.books.v1.CopiesService/TakeCopy has the option library.journal.v1.journaled, \
             and no extension of the program carries it out"
        );
        let without_auth = why(program(&CONTRACTS, vec![journal().await]));
        let option = "has the option unisono.auth.v1.callers";
        assert!(without_auth.contains(option), "{without_auth}");
        let without_authz = Program::new(
            "library",
            "0.0.0",
            &CONTRACTS,
            vec![journal().await, auth(), Arc::new(InputCheck)],
        );
        assert_eq!(
            why(without_authz),
            "/library.loans.v1.LoansService/LendBook has the option unisono.authz.v1.to_call, and \
             no extension of the program carries it out"
        );
        let others = vec![journal().await, auth(), authz()];
        let without_check = Program::new("library", "0.0.0", &CONTRACTS, others);
        assert_eq!(
            why(without_check),
            "library.books.v1.FindBooksRequest.title has the option buf.validate.field, and no \
             extension of the program carries it out"
        );
    }

    /// Whoever writes a contract may put an option anywhere, and nowhere does it say in silence what
    /// nobody does.
    #[tokio::test]
    async fn an_option_that_does_not_stand_on_a_method() {
        type Place = fn(&mut FileDescriptorProto) -> &mut UnknownFields;
        let places: [(&str, Place); 6] = [
            ("library/books/v1/books.proto", |file| {
                &mut file.options.get_or_insert_default().__buffa_unknown_fields
            }),
            ("library.books.v1.BooksService", |file| {
                let service = &mut file.service[0];
                &mut service
                    .options
                    .get_or_insert_default()
                    .__buffa_unknown_fields
            }),
            ("library.books.v1.Book", |file| {
                let message = &mut file.message_type[0];
                &mut message
                    .options
                    .get_or_insert_default()
                    .__buffa_unknown_fields
            }),
            ("library.books.v1.Book.author", |file| {
                let field = &mut file.message_type[0].field[2];
                &mut field.options.get_or_insert_default().__buffa_unknown_fields
            }),
            ("library.books.v1.Genre", |file| {
                let one_of_a_few = &mut file.enum_type[0];
                &mut one_of_a_few
                    .options
                    .get_or_insert_default()
                    .__buffa_unknown_fields
            }),
            ("library.books.v1.Genre.GENRE_NOVEL", |file| {
                let value = &mut file.enum_type[0].value[1];
                &mut value.options.get_or_insert_default().__buffa_unknown_fields
            }),
        ];
        for (name, place) in places {
            let mut files = FileDescriptorSet::decode_from_slice(CONTRACTS[0].descriptors).unwrap();
            let mut files_of_it = files.file.iter_mut();
            let own = files_of_it.find(|one| one.package.as_deref() == Some("library.books.v1"));
            place(own.unwrap()).push(UnknownField {
                number: 50999,
                data: UnknownFieldData::Varint(1),
            });
            let more = Contract {
                descriptors: files.encode_to_vec().leak(),
                ..CONTRACTS[0]
            };
            let started = program(&[more], vec![journal().await, auth()]);
            let expected = format!(
                "{name} has the option 50999, and no extension of the program carries it out"
            );
            assert_eq!(why(started), expected);
        }
    }

    /// `buf lint` finds it too, but whoever writes a contract may not run it.
    #[tokio::test]
    async fn a_method_that_does_not_say_who_may_call_it() {
        let mut files = FileDescriptorSet::decode_from_slice(CONTRACTS[0].descriptors).unwrap();
        let mut services = files.file.iter_mut().flat_map(|file| &mut file.service);
        let copies = services.find(|one| one.name.as_deref() == Some("CopiesService"));
        copies.unwrap().method[0].options = MessageField::none();
        let silent = Contract {
            descriptors: files.encode_to_vec().leak(),
            ..CONTRACTS[0]
        };
        assert_eq!(
            why(program(&[silent], vec![journal().await, auth()])),
            "/library.books.v1.CopiesService/TakeCopy: it does not say who may call it: \
             (unisono.auth.v1.callers)"
        );
    }

    /// An agent would find the tools of another contract, or none, and nobody would hear of it.
    #[tokio::test]
    async fn a_contract_with_the_tools_of_another_one() {
        let [books, loans] = CONTRACTS;
        for (tools, method) in [
            (loans.tools, "BooksService/FindBooks"),
            (r#"{ "tools": [] }"#, "BooksService/FindBooks"),
            ("nothing", "expected ident"),
        ] {
            let mixed = why(program(
                &[Contract { tools, ..books }],
                vec![journal().await, auth()],
            ));
            assert!(
                mixed.starts_with("A contract cannot be read: its tools"),
                "{mixed}"
            );
            assert!(mixed.contains(method), "{mixed}");
        }
    }

    /// An agent that has subscribed would wait for ever.
    #[tokio::test]
    async fn a_contract_with_an_event_that_nobody_describes() {
        let [books, _] = CONTRACTS;
        let mut tools: Value = serde_json::from_str(books.tools).unwrap();
        let events = tools.as_object_mut().unwrap().remove("events").unwrap();
        assert_eq!(events[0]["name"], "book.returned");
        let silent = Contract {
            tools: tools.to_string().leak(),
            ..books
        };
        assert_eq!(
            why(program(&[silent], vec![journal().await, auth()])),
            "A contract cannot be read: its events are not the methods that it marks: \
             /library.books.v1.BooksService/ListReturnedBooks"
        );
    }

    #[tokio::test]
    async fn a_component_whose_contract_the_program_was_not_given() {
        let extensions = vec![journal().await, auth()];
        let program = program(&[loans_api::CONTRACT], extensions).unwrap();
        let unknown = why(program.component(Shelf::new(Publisher::default()).books()));
        let expected = "The program does not know the contract of library.books.v1.BooksService/";
        assert!(unknown.starts_with(expected), "{unknown}");
    }

    #[tokio::test]
    async fn two_methods_that_would_be_one_tool() {
        let program = program(&CONTRACTS, vec![journal().await, auth()]).unwrap();
        let books = program
            .component(Shelf::new(Publisher::default()).books())
            .unwrap();
        let twice = why(program.open(&[books.clone(), books]));
        let expected = "Two methods would be one tool of MCP: FindBooks";
        assert_eq!(twice, expected);
    }

    /// As in a container that holds nothing but the program. Only another process can have another
    /// environment.
    #[cfg_attr(not(target_os = "linux"), ignore = "it has functions for it")]
    #[test]
    fn a_system_without_certificates_calls_nobody_over_tls() {
        const NOWHERE: &str = "/no/such";
        if env::var("SSL_CERT_FILE").is_ok_and(|file| file == NOWHERE) {
            let program = Program::new("library", "0.0.0", &[], Vec::new()).unwrap();
            let refused = why(program.at(Uri::from_static("https://books.test")));
            let expected = "No neighbour can be called at https://…, because this system does not say \
                            which certificates are good: ";
            assert!(refused.starts_with(expected), "{refused}");
            let what_to_do = ". On Linux the package ca-certificates does it";
            assert!(refused.ends_with(what_to_do), "{refused}");
            assert!(program.at(Uri::from_static("http://books.test")).is_ok());
            return;
        }
        let itself = "start::a_system_without_certificates_calls_nobody_over_tls";
        let mut again = Command::new(env::current_exe().unwrap());
        again.args([itself, "--exact", "--nocapture"]);
        again.envs([("SSL_CERT_FILE", NOWHERE), ("SSL_CERT_DIR", NOWHERE)]);
        let Output { status, stdout, .. } = again.output().unwrap();
        let said = String::from_utf8_lossy(&stdout);
        assert!(status.success() && said.contains("1 passed"), "{said}");
    }

    #[tokio::test]
    async fn mcp_at_an_address_that_is_none_or_that_a_method_has() {
        let program = program(&CONTRACTS, vec![journal().await, auth()]).unwrap();
        let neighbour = program.at(Uri::from_static("http://books.test")).unwrap();
        for wrong in [
            "",
            "/",
            "mcp",
            ".evil.test/mcp",
            "/..",
            "/mcp/../books",
            "/./mcp",
            "/mcp/",
            "//mcp",
            "/mcp//books",
            "/{mcp}",
            "/mcp?of=books",
            "/m cp",
        ] {
            let expected = format!(
                "MCP needs an address of its own below that of the program, such as /mcp, and this \
                 is {wrong:?}"
            );
            assert_eq!(why(program.clone().with_mcp_at(wrong)), expected);
            // Behind the address of the neighbour it could even make that of somebody else.
            assert_eq!(why(neighbour.clone().over_mcp(wrong)), expected);
        }
        let books = program
            .component(Shelf::new(Publisher::default()).books())
            .unwrap();
        let of_a_method = "/library.books.v1.BooksService/GetBook";
        let there = program.with_mcp_at(of_a_method).unwrap();
        let refused = why(there.open(&[books]));
        assert!(refused.contains(of_a_method), "{refused}");
    }

    /// Whoever gives them in the wrong order would have a program that breaks calls off too early.
    #[tokio::test]
    async fn times_for_a_call_that_contradict_each_other() {
        let set = async |usually, at_most| {
            let program = program(&CONTRACTS, vec![journal().await, auth()]).unwrap();
            program
                .with_time_for_a_call(Duration::from_secs(usually), Duration::from_millis(at_most))
        };
        set(30, 30_000)
            .await
            .expect("the control: they may be the same");
        assert_eq!(
            why(set(60, 1500).await),
            "with_time_for_a_call takes first the time for a call whose caller names none, and then \
             the longest for any. Here they are 60s and 1.5s, and the first has to be more than zero \
             and no more than the second"
        );
        assert!(why(set(0, 1000).await).contains("Here they are 0ns and 1s"));
    }
}
