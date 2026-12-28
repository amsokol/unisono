//! A program whose parts do not fit does not start.

#[cfg(test)]
mod start {
    use std::{env::temp_dir, process};

    use journal::Journal;
    use unisono::{App, Settings, StartError};
    use unisono_sign_in::SignIn;

    fn sign_in() -> SignIn {
        SignIn::new(&unisono_sign_in::Settings {
            issuer: "http://issuer.test".to_owned(),
            audience: "library".to_owned(),
            public_address: "http://library.test".to_owned(),
            keys: None,
        })
        .unwrap()
    }

    async fn journal() -> Journal {
        let name = format!("unisono-start-{}.jsonl", process::id());
        Journal::open(&temp_dir().join(name)).await.unwrap()
    }

    fn library() -> App {
        App::new("library")
            .component(books::component())
            .component(loans::component())
    }

    async fn start(app: App) -> Result<(), StartError> {
        let settings = Settings {
            listen: Some("127.0.0.1:0".parse().unwrap()),
            ..Settings::default()
        };
        app.start(&settings).await.map(|_| ())
    }

    #[tokio::test]
    async fn a_mark_that_no_extension_answers_for_keeps_a_program_from_starting() {
        let whole = library().extension(journal().await).extension(sign_in());
        start(whole).await.expect("the control: nothing is missing");
        let without_journal = library().extension(sign_in());
        let without_sign_in = library().extension(journal().await);
        for (app, mark) in [
            (without_journal, "x-journaled"),
            (without_sign_in, "smithy.api.httpBearerAuth"),
        ] {
            let error = start(app).await.unwrap_err().to_string();
            let expected = format!(
                "the component books: nobody answers for `{mark}`: the program needs an extension for it"
            );
            assert_eq!(error, expected);
        }
    }
}
