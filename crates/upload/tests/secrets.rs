//! Secrets go to the keychain and nowhere else: not into the values the settings file keeps, not
//! into an error (even when the host quotes the key back), not into a request to anyone but the
//! provider that needs it. The keychain here is keyring-core's mock store.

mod support;

use glimpsfy_upload::engine::{Stored, PAIR_TAKEN};
use glimpsfy_upload::http::HttpClient;
use glimpsfy_upload::secrets::SecretStore;
use glimpsfy_upload::{providers, ProviderId, UploadData, UploadError, Uploader};
use keyring_core::api::CredentialStoreApi;
use serde_json::{json, Value};
use support::{Reply, TestServer};

const IMGBB_KEY: &str = "imgbb-key-4f1c9e";
const S3_SECRET: &str = "s3/secret+key=7a2b";
const TOKEN: &str = "Bearer sxcu-token-9d81";
const ARGUMENT: &str = "argument-secret-55aa";

/// Every host of this test quotes the whole request back in its refusal, as a careless server
/// might.
fn echoing_server() -> TestServer {
    TestServer::start(|request| {
        let mut echo = format!("{} {}\n", request.method, request.target);
        for (name, value) in &request.headers {
            echo.push_str(&format!("{name}: {value}\n"));
        }
        echo.push_str(&String::from_utf8_lossy(&request.body));
        Reply::json(401, json!({ "error": { "message": echo }, "message": echo }))
    })
}

fn secrets_in(text: &str) -> Vec<&'static str> {
    [IMGBB_KEY, S3_SECRET, TOKEN, ARGUMENT]
        .into_iter()
        .filter(|secret| text.contains(secret) || text.contains(&secret.replace('/', "%2F").replace('+', "%2B")))
        .collect()
}

#[test]
fn secrets_stay_in_the_keychain_and_out_of_settings_errors_and_other_requests() {
    let server = echoing_server();
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers_at(&server.url),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let imgbb = ProviderId::new(providers::IMGBB);
    let s3 = ProviderId::new(providers::S3);
    let custom = ProviderId::new(providers::CUSTOM);

    uploader.set_secret(&imgbb, "apiKey", IMGBB_KEY).expect("the key is stored");
    uploader.set_secret(&s3, "secretAccessKey", S3_SECRET).expect("the secret is stored");
    // A ShareX file brings its token and argument: both go to the keychain on import.
    let sxcu = json!({
        "Version": "17.0.0", "DestinationType": "ImageUploader", "RequestMethod": "POST",
        "RequestURL": format!("{}/custom", server.origin()), "Body": "MultipartFormData",
        "FileFormName": "file", "Headers": { "Authorization": TOKEN }, "Arguments": { "key": ARGUMENT },
        "URL": "{json:url}"
    });
    let imported = uploader.import_sxcu(&sxcu.to_string(), |_| Ok(None)).expect("the file imports");
    let custom_values = serde_json::to_value(&imported.values).expect("values serialize");

    // What the settings file would keep holds names only.
    let settings = json!({ "providers": {
        "imgbb": {}, "custom": custom_values,
        "s3": { "endpoint": server.origin(), "region": "us-east-1", "bucket": "bucket",
                "addressing": "path", "accessKeyId": "AKIDTEST" }
    }});
    assert!(secrets_in(&settings.to_string()).is_empty(), "a secret reached the settings: {settings}");
    for (provider, key) in
        [(&imgbb, "apiKey"), (&s3, "secretAccessKey"), (&custom, "headers:Authorization"), (&custom, "arguments:key")]
    {
        assert!(uploader.secret_status(provider, key).expect("a status"), "{provider} {key} is not in the keychain");
    }

    // Each upload is refused by a host that quotes the request; the error must not quote a secret.
    for provider in [&imgbb, &s3, &custom] {
        let values: &Value = &settings["providers"][provider.as_str()];
        let confirmed = [uploader.consent_key(provider, Some(values)).expect("a consent key")];
        let stored = Stored { values: Some(values), confirmed: &confirmed };
        let pending = uploader
            .begin(provider, stored, UploadData::Bytes(b"png bytes".to_vec().into()), "shot.png", "image/png")
            .expect("an admitted upload");
        let error = uploader.run(pending, &|_| {}).expect_err("the host refused");
        assert!(matches!(error, UploadError::Provider { .. }), "{provider}: {error:?}");
        let text = format!("{error} {error:?}");
        assert!(secrets_in(&text).is_empty(), "{provider}'s error carries a secret: {text}");
        let tested = uploader.test(uploader.snapshot(), provider, stored).expect_err("the host refused the test");
        let text = format!("{tested} {tested:?}");
        assert!(secrets_in(&text).is_empty(), "{provider}'s test error carries a secret: {text}");
    }

    let requests = server.requests();
    for request in &requests {
        // A key never travels in an address, where proxies and server logs keep it.
        assert!(secrets_in(&request.target).is_empty(), "a secret in the address {}", request.target);
        // The S3 secret signs requests; it is never sent at all.
        let raw = format!("{:?} {}", request.headers, String::from_utf8_lossy(&request.body));
        assert!(!raw.contains(S3_SECRET), "the S3 secret left the machine");
    }

    // Removing a secret removes it: the next upload stops before any request.
    let before = requests.len();
    uploader.remove_secret(&imgbb, "apiKey").expect("the key is removed");
    assert!(!uploader.secret_status(&imgbb, "apiKey").expect("a status"));
    let confirmed = [providers::IMGBB.to_string()];
    let empty = json!({});
    let stored = Stored { values: Some(&empty), confirmed: &confirmed };
    let begun = uploader.begin(&imgbb, stored, UploadData::Bytes(b"png".to_vec().into()), "a.png", "image/png");
    assert!(matches!(begun, Err(UploadError::MissingSecret { .. })), "{begun:?}");
    assert_eq!(server.requests().len(), before);
}

/// A header or argument whose value is not in the keychain stops the upload instead of leaving
/// without it, and a renamed one keeps its value.
#[test]
fn a_secret_pair_without_a_value_is_an_error_and_a_rename_keeps_the_value() {
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    let values = |header: &str| json!({ "requestUrl": "https://share.example.dev/upload", "url": "{json:url}", "headers": [header] });
    let missing = |header: &str| {
        let issues = uploader.validate(&custom, Some(&values(header))).expect("the form is checked");
        issues.iter().any(|issue| issue.is_error() && issue.params.get("name").is_some_and(|name| name == header))
    };

    assert!(missing("Authorisation"));
    uploader.set_secret(&custom, "headers:Authorisation", TOKEN).expect("stored");
    assert!(!missing("Authorisation"));
    uploader.rename_pair(&custom, "headers", "Authorisation", "Authorization", || Ok(())).expect("renamed");
    assert!(!missing("Authorization"));
    assert!(missing("Authorisation"));
}

/// A rename that fails halfway, in the keychain or while the settings are saved, leaves the value
/// under the name the settings keep, and a store that ignores case keeps its one item when only
/// the case changes.
#[test]
fn a_rename_never_loses_the_value() {
    let store = keyring_core::mock::Store::new().expect("the mock keychain");
    let custom = ProviderId::new(providers::CUSTOM);
    let uploader =
        |secrets: SecretStore| Uploader::new(glimpsfy_upload::builtin_providers(), secrets, HttpClient::for_tests());
    let entry = |key: &str| store.build("com.aenzenith.glimpsfy.upload.custom", key, None).expect("a mock entry");
    let value = |key: &str| entry(key).get_password().ok();
    let plain = uploader(SecretStore::with_store(store.clone()));
    plain.set_secret(&custom, "headers:authorization", TOKEN).expect("stored");

    // The keychain refuses the new name.
    let refused = entry("headers:Authorization");
    let cred: &keyring_core::mock::Cred = refused.as_any().downcast_ref().expect("a mock credential");
    cred.set_error(keyring_core::Error::Invalid("value".into(), "refused".into()));
    let failed = plain.rename_pair(&custom, "headers", "authorization", "Authorization", || panic!("saved"));
    assert!(matches!(failed, Err(UploadError::Keychain(_))), "{failed:?}");
    assert_eq!(value("headers:authorization").as_deref(), Some(TOKEN));

    // The settings file cannot be written, so the new key goes again.
    let disk_full = || Err(std::io::Error::other("disk full").into());
    let failed = plain.rename_pair(&custom, "headers", "authorization", "Authorization", disk_full);
    assert!(matches!(failed, Err(UploadError::Io(_))), "{failed:?}");
    assert_eq!(value("headers:authorization").as_deref(), Some(TOKEN));
    assert_eq!(value("headers:Authorization"), None);

    // The Credential Manager would read both names as one item, which a removal would take away.
    let folding = uploader(SecretStore::with_store(store.clone()).ignoring_case());
    folding.rename_pair(&custom, "headers", "authorization", "Authorization", || Ok(())).expect("renamed");
    assert_eq!(value("headers:authorization").as_deref(), Some(TOKEN));

    // A window that still shows the old rows renames onto a name another row stored a value under
    // meanwhile: the rename is refused and both values stay.
    plain.set_secret(&custom, "headers:X-Other", "other-token").expect("stored");
    let taken = plain.rename_pair(&custom, "headers", "authorization", "X-Other", || panic!("saved"));
    assert!(matches!(&taken, Err(UploadError::InvalidConfig { reason, .. }) if reason == PAIR_TAKEN), "{taken:?}");
    assert_eq!(value("headers:authorization").as_deref(), Some(TOKEN));
    assert_eq!(value("headers:X-Other").as_deref(), Some("other-token"));
}

/// What a template makes of a secret, and a secret the host writes back in another encoding, stay
/// out of the error as well as the stored text does, and a host's long answer is cut only after
/// they are gone, so no piece of one survives the cut.
#[test]
fn computed_and_reencoded_secrets_stay_out_of_errors() {
    const PARAMETER: &str = "kumquat orchid/77 vellum";
    const HEADER: &str = "{base64:glimpsfy-hidden-header-value}";
    // The host quotes the parameter decoded and form-encoded again (`+` for a space), then pads
    // its answer so the header's value, as the request carried it, sits across the 300th character.
    let server = TestServer::start(|request| {
        let query = request.target.split_once('?').map(|(_, query)| query).unwrap_or_default();
        let raw = url::form_urlencoded::parse(query.as_bytes()).find(|(name, _)| name == "token").unwrap().1;
        let form: String = url::form_urlencoded::byte_serialize(raw.as_bytes()).collect();
        let prefix = format!("rejected {raw} as {form} ");
        let pad = "x".repeat(290 - prefix.len());
        let header = request.header("x-key").unwrap_or_default();
        Reply::json(401, json!({ "error": { "message": format!("{prefix}{pad}{header} and more") } }))
    });
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader.set_secret(&custom, "parameters:token", PARAMETER).expect("stored");
    uploader.set_secret(&custom, "headers:X-Key", HEADER).expect("stored");
    let values = json!({ "requestUrl": format!("{}/up", server.origin()), "parameters": ["token"],
                         "headers": ["X-Key"], "urlTemplate": "{json:url}" });
    let confirmed = [uploader.consent_key(&custom, Some(&values)).expect("a consent key")];
    let stored = Stored { values: Some(&values), confirmed: &confirmed };
    let pending = uploader
        .begin(&custom, stored, UploadData::Bytes(b"png".to_vec().into()), "shot.png", "image/png")
        .expect("an admitted upload");
    let error = uploader.run(pending, &|_| {}).expect_err("the host refused");
    assert!(matches!(error, UploadError::Provider { .. }), "{error:?}");

    let sent = &server.requests()[0];
    let computed = sent.header("x-key").expect("the header was sent").to_string();
    assert_ne!(computed, HEADER, "the template was not filled");
    let form: String = url::form_urlencoded::byte_serialize(PARAMETER.as_bytes()).collect();
    let text = format!("{error} {error:?}");
    for secret in [PARAMETER, form.as_str(), computed.as_str()] {
        let chars: Vec<char> = secret.chars().collect();
        for piece in chars.windows(6).map(|w| w.iter().collect::<String>()) {
            assert!(!text.contains(&piece), "the error keeps {piece:?} of {secret:?}: {text}");
        }
    }
}

/// A token sent as a parameter never becomes the link: `{responseurl}` of an answer without a
/// redirect reads the request's address without its parameters.
#[test]
fn a_link_read_from_the_request_address_carries_no_parameter() {
    const TOKEN_VALUE: &str = "kumquat-orchid-77";
    let server = TestServer::start(|_| Reply::json(200, json!({})));
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader.set_secret(&custom, "parameters:token", TOKEN_VALUE).expect("stored");
    let values = json!({ "requestUrl": format!("{}/up", server.origin()), "parameters": ["token"],
                         "urlTemplate": "{responseurl}" });
    let confirmed = [uploader.consent_key(&custom, Some(&values)).expect("a consent key")];
    let stored = Stored { values: Some(&values), confirmed: &confirmed };
    let pending = uploader
        .begin(&custom, stored, UploadData::Bytes(b"png".to_vec().into()), "shot.png", "image/png")
        .expect("an admitted upload");
    let result = uploader.run(pending, &|_| {}).expect("the upload went through");

    assert!(server.requests()[0].target.contains(TOKEN_VALUE), "the token was not sent");
    assert_eq!(result.url, format!("{}/up", server.origin()));
}

/// A host that writes the request's token back into the link it answers with, here in a
/// `Location` with lower-case percent escapes, has the upload refused: the link would reach the
/// clipboard, the browser and the history with the token in it.
#[test]
fn a_link_that_echoes_a_token_is_refused() {
    const TOKEN_VALUE: &str = "kumquat/orchid+77";
    let server = TestServer::start(|request| {
        let query = request.target.split_once('?').map(|(_, query)| query.to_lowercase()).unwrap_or_default();
        let host = request.header("host").unwrap_or_default().to_string();
        Reply::json(201, json!({})).header("Location", &format!("http://{host}/view?{query}"))
    });
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader.set_secret(&custom, "parameters:token", TOKEN_VALUE).expect("stored");
    let values = json!({ "requestUrl": format!("{}/up", server.origin()), "parameters": ["token"],
                         "urlTemplate": "{responseurl}" });
    let confirmed = [uploader.consent_key(&custom, Some(&values)).expect("a consent key")];
    let stored = Stored { values: Some(&values), confirmed: &confirmed };
    let pending = uploader
        .begin(&custom, stored, UploadData::Bytes(b"png".to_vec().into()), "shot.png", "image/png")
        .expect("an admitted upload");
    let outcome = uploader.run(pending, &|_| {});

    assert!(server.requests()[0].target.contains("kumquat%2Forchid%2B77"), "the token was not sent encoded");
    assert!(matches!(outcome, Err(UploadError::SecretInLink { .. })), "{outcome:?}");
}

/// Runs one upload of `shot.png` to the custom host with `values`, confirmed first.
fn upload_custom(uploader: &Uploader, values: &Value) -> glimpsfy_upload::Result<glimpsfy_upload::UploadResult> {
    let custom = ProviderId::new(providers::CUSTOM);
    let confirmed = [uploader.consent_key(&custom, Some(values)).expect("a consent key")];
    let stored = Stored { values: Some(values), confirmed: &confirmed };
    let pending = uploader
        .begin(&custom, stored, UploadData::Bytes(b"png".to_vec().into()), "shot.png", "image/png")
        .expect("an admitted upload");
    uploader.run(pending, &|_| {})
}

/// A `{random:}` value that gives either the file name or a token keeps the token out of the
/// error whichever branch the request took: the value is learnt from the one fill the request
/// carried, so a second fill that takes the file name's branch cannot pass it as harmless.
#[test]
fn a_token_from_a_random_branch_stays_out_of_errors() {
    const TOKEN_VALUE: &str = "super-secret-token";
    let server = echoing_server();
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader
        .set_secret(&custom, "parameters:token", &format!("{{random:{{filename}}|{TOKEN_VALUE}}}"))
        .expect("stored");
    let values = json!({ "requestUrl": format!("{}/up", server.origin()), "parameters": ["token"],
                         "urlTemplate": "{json:url}" });

    // Each branch is taken half the time, so forty uploads that all miss the token's branch come
    // once in 2^40 runs.
    let mut carried = 0;
    for _ in 0..40 {
        let error = upload_custom(&uploader, &values).expect_err("the host refused");
        let text = format!("{error} {error:?}");
        assert!(!text.contains(TOKEN_VALUE), "the error keeps the token: {text}");
        carried += usize::from(server.requests().last().expect("a request").target.contains(TOKEN_VALUE));
    }
    assert!(carried > 0, "no request took the token's branch");
}

/// A link is refused when a credential stands in any part of it, the path included and decoded,
/// and kept when it repeats only public values: a folder, the file name, or a short credential's
/// letters inside a longer word or a parameter's name.
#[test]
fn a_link_with_a_credential_is_refused_and_one_with_public_values_is_kept() {
    let links = [
        ("/shots/kumquat-orchid-77/shot.png", true),
        ("/shots/kumquat%2dorchid%2D77", true),
        ("/i/a1b/shot.png", true),
        ("/shots/shot.png?folder=shots&file=shot.png", false),
        ("/i/a1bc.png?a1b=1", false),
    ];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let server = TestServer::start(move |request| {
        let path = links[next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)].0;
        let host = request.header("host").unwrap_or_default().to_string();
        Reply::json(200, json!({ "url": format!("http://{host}{path}") }))
    });
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader.set_secret(&custom, "parameters:token", "kumquat-orchid-77").expect("stored");
    uploader.set_secret(&custom, "parameters:folder", "shots").expect("stored");
    uploader.set_secret(&custom, "parameters:key", "a1b").expect("stored");
    let values = json!({ "requestUrl": format!("{}/up", server.origin()), "parameters": ["token", "folder", "key"],
                         "urlTemplate": "{json:url}" });

    for (path, refused) in links {
        let outcome = upload_custom(&uploader, &values);
        match refused {
            true => assert!(matches!(outcome, Err(UploadError::SecretInLink { .. })), "{path}: {outcome:?}"),
            false => assert!(outcome.is_ok(), "{path}: {outcome:?}"),
        }
    }
}

/// A token a call computed into the address's path stays out of the host's error, and a link is
/// refused when it carries a credential in another shape than the one sent: the token word of an
/// `Authorization` header, a parameter percent-encoded twice, or its Base64 (URL-safe and
/// unpadded, or standard in an encoded query value). A link with none of them is kept.
#[test]
fn a_path_token_a_header_word_and_reencoded_credentials_are_found() {
    const PATH_TOKEN: &str = "cHJpdmF0ZS1wYXRoLXRva2Vu"; // `{base64:private-path-token}`
    let answers = [
        None,
        Some("/i/shot.png?token=private-token-123"),
        Some("/i/kumquat%253Forchid%253E77"),
        Some("/i/a3VtcXVhdD9vcmNoaWQ-Nzc.png"),
        Some("/i/shot.png?h=a3VtcXVhdD9vcmNoaWQ%2BNzc%3D"),
        Some("/i/shot.png"),
    ];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let server =
        TestServer::start(move |request| match answers[next.fetch_add(1, std::sync::atomic::Ordering::SeqCst)] {
            None => Reply::json(401, json!({ "error": { "message": format!("rejected {}", request.target) } })),
            Some(path) => {
                let host = request.header("host").unwrap_or_default().to_string();
                Reply::json(200, json!({ "url": format!("http://{host}{path}") }))
            }
        });
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let custom = ProviderId::new(providers::CUSTOM);
    uploader.set_secret(&custom, "headers:Authorization", "Bearer private-token-123").expect("stored");
    uploader.set_secret(&custom, "parameters:token", "kumquat?orchid>77").expect("stored");
    let values = json!({ "requestUrl": format!("{}/up/{{base64:private-path-token}}", server.origin()),
                         "headers": ["Authorization"], "parameters": ["token"], "urlTemplate": "{json:url}" });

    let error = upload_custom(&uploader, &values).expect_err("the host refused");
    assert!(server.requests()[0].target.contains(PATH_TOKEN), "the path token was not sent");
    let text = format!("{error} {error:?}");
    assert!(!text.contains(PATH_TOKEN), "the error keeps the path's token: {text}");
    for path in answers.iter().flatten() {
        let outcome = upload_custom(&uploader, &values);
        match *path == "/i/shot.png" {
            true => assert!(outcome.is_ok(), "{path}: {outcome:?}"),
            false => assert!(matches!(outcome, Err(UploadError::SecretInLink { .. })), "{path}: {outcome:?}"),
        }
    }
}
