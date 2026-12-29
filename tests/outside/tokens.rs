//! Which tokens let somebody in and which do not.

use std::time::Duration;

use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde_json::{Value, json};
use tokio::time::sleep;
use unisono_sign_in::test_support::{Key, now};

use crate::{
    LIST_LOANS,
    programs::{Form, Library},
};

/// How the library answers somebody who comes with this token.
async fn status(library: &Library, token: &str) -> u16 {
    let answer = library.call(LIST_LOANS, Some(token), &json!({})).await;
    if answer.status == 401 {
        let challenge = answer.header("www-authenticate");
        assert!(challenge.contains(r#"error="invalid_token""#), "{token}");
    }
    answer.status.as_u16()
}

#[tokio::test]
async fn a_token_that_is_not_exactly_right_is_refused() {
    let library = Library::open(Form::Together).await;
    let (good, key) = (library.issuer.claims(), &library.key);
    let right = status(&library, &key.sign(&good)).await;
    assert_eq!(right, 200, "the control: this one is right");

    let changed = |name: &str, value: Value| {
        let mut claims = good.clone();
        claims[name] = value;
        key.sign(&claims)
    };
    let without = |name: &str| {
        let mut claims = good.clone();
        claims.as_object_mut().unwrap().remove(name);
        key.sign(&claims)
    };
    let unsigned = {
        let signed = key.sign(&good);
        let claims = signed.split('.').nth(1).unwrap();
        // {"alg":"none","kid":"current"}
        format!("eyJhbGciOiJub25lIiwia2lkIjoiY3VycmVudCJ9.{claims}.")
    };
    let public_key_as_secret = {
        let header = Header {
            kid: Some(key.id.clone()),
            ..Header::new(Algorithm::HS256)
        };
        let secret = EncodingKey::from_secret(&key.public_bytes()).unwrap();
        encode(&header, &good, &secret).unwrap()
    };
    let same_name = Key::new(&key.id);
    let cases = [
        ("no token at all", "nonsense".to_owned()),
        ("expired", changed("exp", json!(now() - 120))),
        ("without expiry", without("exp")),
        ("not valid yet", changed("nbf", json!(now() + 120))),
        ("of another issuer", changed("iss", json!("https://a.test"))),
        ("without issuer", without("iss")),
        ("meant for someone else", changed("aud", json!("account"))),
        ("meant for nobody", without("aud")),
        ("without a person", without("sub")),
        ("not signed", unsigned),
        ("signed with the public key", public_key_as_secret),
        // There is one way to sign, so another one is wrong even with the right key.
        ("signed as RS384", key.sign_as(Algorithm::RS384, &good)),
        ("signed as RS512", key.sign_as(Algorithm::RS512, &good)),
        ("signed as PS256", key.sign_as(Algorithm::PS256, &good)),
        ("signed with a key of the same name", same_name.sign(&good)),
        ("signed with a key of nobody", Key::new("x").sign(&good)),
    ];
    for (what, token) in cases {
        assert_eq!(status(&library, &token).await, 401, "a token {what}");
    }
}

#[tokio::test]
async fn a_key_that_does_not_sign_is_not_accepted() {
    let library = Library::open(Form::Together).await;
    let (signing, encrypting) = (Key::new("signing"), Key::new("encrypting"));
    // An issuer may leave out what a key is for.
    let silent = Key::new("silent");
    let mut without_use = silent.published();
    without_use.as_object_mut().unwrap().remove("use");
    let mut other_use = encrypting.published();
    other_use["use"] = "enc".into();
    // Keys of a kind that the program does not know must not get in the way either.
    let unknown = json!({ "kty": "new", "kid": "x" });
    let keys = vec![unknown, other_use, without_use, signing.published()];
    library.issuer.publish(Some(keys));
    let claims = library.issuer.claims();
    assert_eq!(status(&library, &signing.sign(&claims)).await, 200);
    assert_eq!(status(&library, &silent.sign(&claims)).await, 200);
    assert_eq!(status(&library, &encrypting.sign(&claims)).await, 401);
}

#[tokio::test]
async fn a_new_key_of_the_issuer_replaces_the_old_one() {
    let library = Library::open(Form::Together).await;
    let (old, new) = (&library.key, Key::new("new"));
    let claims = library.issuer.claims();
    assert_eq!(status(&library, &old.sign(&claims)).await, 200);

    library.issuer.publish(Some(vec![new.published()]));
    assert_eq!(status(&library, &new.sign(&claims)).await, 401);
    let asked = library.issuer.asked();
    assert_eq!(asked, 1, "made-up keys do not turn into load on the issuer");
    sleep(Duration::from_millis(1100)).await;
    assert_eq!(status(&library, &new.sign(&claims)).await, 200);
    assert_eq!(status(&library, &old.sign(&claims)).await, 401);
}
