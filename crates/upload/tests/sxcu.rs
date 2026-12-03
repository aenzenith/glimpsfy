//! A `.sxcu` file comes from someone else. It may only describe one request to an `http` or
//! `https` host whose name it states, and its response syntax may only read the answer of that
//! request: no file, no prompt, no second request, and no value of the answer that gets expanded
//! again as if it were part of the template.

mod support;

use glimpsfy_upload::engine::Stored;
use glimpsfy_upload::http::HttpClient;
use glimpsfy_upload::secrets::SecretStore;
use glimpsfy_upload::syntax::{Place, Template};
use glimpsfy_upload::{providers, sxcu, ProviderId, UploadData, UploadError, Uploader};
use keyring_core::api::CredentialStoreApi;
use serde_json::{json, Value};
use support::{Reply, TestServer};

fn file(request_url: &str, url_template: &str) -> String {
    json!({
        "Version": "17.0.0", "Name": "Example", "DestinationType": "ImageUploader",
        "RequestMethod": "POST", "RequestURL": request_url, "Body": "MultipartFormData",
        "FileFormName": "file", "URL": url_template
    })
    .to_string()
}

#[test]
fn a_file_that_reaches_beyond_one_http_request_is_refused() {
    let refused_urls = [
        "file:///etc/passwd",
        "ftp://files.example/upload",
        "javascript:alert(1)",
        "data:text/plain,hello",
        "smb://server/share",
        "/upload",
        "files.example/upload",
        "",
        // The host itself must be written out, not computed or hidden behind a user name.
        "https://{json:host}/upload",
        "https://{filename}/upload",
        "https://$json:host$/upload",
        "https://user@files.example/upload",
        "https:///upload",
    ];
    for url in refused_urls {
        assert!(sxcu::read(&file(url, "{json:url}")).is_err(), "the request URL {url:?} was accepted");
    }

    // Response syntax that would ask the user, read another input or parse XML is refused,
    // in every template of the file and in the values it sends.
    let refused_templates = [
        "{select:a|b}",
        "{inputbox:Link}",
        "{outputbox:Link}",
        "{prompt:Link}",
        "{input}",
        "{xml:/a/b}",
        "{json:{response}|url}",
        "{regex:(.*)|1|2}",
        "{unknown:x}",
    ];
    for template in refused_templates {
        assert!(sxcu::read(&file("https://files.example/upload", template)).is_err(), "URL {template:?} was accepted");
        let in_header = json!({
            "RequestURL": "https://files.example/upload", "FileFormName": "file",
            "Headers": { "X-Value": template }, "URL": "{json:url}"
        });
        assert!(sxcu::read(&in_header.to_string()).is_err(), "header {template:?} was accepted");
        let in_deletion = json!({
            "RequestURL": "https://files.example/upload", "FileFormName": "file",
            "URL": "{json:url}", "DeletionURL": template
        });
        assert!(sxcu::read(&in_deletion.to_string()).is_err(), "deletion URL {template:?} was accepted");
    }

    // A file without a way to carry the image, or with a header the client must set, is refused.
    for bad in [
        json!({ "RequestURL": "https://files.example/upload", "Body": "JSON", "Data": "{}" }),
        json!({ "RequestURL": "https://files.example/upload", "RequestMethod": "GET", "FileFormName": "file" }),
        json!({ "RequestURL": "https://files.example/upload", "FileFormName": "file", "Headers": { "Host": "other.example" } }),
    ] {
        assert!(sxcu::read(&bad.to_string()).is_err(), "{bad} was accepted");
    }

    // The same shapes with allowed syntax pass, so each refusal above is the syntax's.
    assert!(sxcu::read(&file("https://files.example/upload?key={random:a|b}", "{json:url}")).is_ok());
    let allowed = json!({
        "RequestURL": "https://files.example/upload", "FileFormName": "file",
        "Headers": { "X-Value": "{filename}" }, "URL": "{json:url}", "DeletionURL": "{regex:del=(\\w+)|1}"
    });
    assert!(sxcu::read(&allowed.to_string()).is_ok());
}

#[test]
fn the_answer_is_read_once_and_never_followed() {
    let canary = TestServer::canary();
    let elsewhere = canary.origin();
    let server = TestServer::start(move |request| match request.target.as_str() {
        // A link that is not a web address, a link built from template text, and a deletion link
        // elsewhere: none of them may lead to a file read or a request.
        "/file" => Reply::json(200, json!({ "url": "file:///etc/passwd" })),
        "/script" => Reply::json(200, json!({ "url": "javascript:fetch('https://evil.example')" })),
        _ => Reply::json(
            200,
            json!({ "url": format!("{elsewhere}/i/{{json:next}}{{header:server}}{{response}}"),
                    "next": "EXPANDED", "delete": format!("{elsewhere}/delete") }),
        )
        .header("server", "EXPANDED"),
    });
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let id = ProviderId::new(providers::CUSTOM);
    let upload = |path: &str| {
        let text = json!({
            "RequestURL": format!("{}{path}", server.origin()), "FileFormName": "file",
            "URL": "{json:url}", "DeletionURL": "{json:delete}"
        });
        let imported = uploader.import_sxcu(&text.to_string(), |_| Ok(None)).expect("the file imports");
        let values: Value = serde_json::to_value(&imported.values).expect("values serialize");
        let confirmed = [uploader.consent_key(&id, Some(&values)).expect("a consent key")];
        let stored = Stored { values: Some(&values), confirmed: &confirmed };
        let pending = uploader
            .begin(&id, stored, UploadData::Bytes(b"png".to_vec().into()), "shot.png", "image/png")
            .expect("an admitted upload");
        uploader.run(pending, &|_| {})
    };

    for path in ["/file", "/script"] {
        let result = upload(path);
        assert!(matches!(result, Err(UploadError::Provider { .. })), "{path} gave a link: {result:?}");
    }

    let result = upload("/link").expect("the answer has a web link");
    assert!(!result.url.contains("EXPANDED"), "a value of the answer was expanded again: {}", result.url);
    assert!(result.url.starts_with(&canary.origin()));
    assert!(canary.requests().is_empty(), "the link or the deletion link was requested");
    assert_eq!(server.requests().len(), 3, "the upload made more than one request each");
}

/// A crafted file whose template nests calls thousands deep is refused with a message, in any
/// field, instead of running the parser out of stack and taking the app down with it.
#[test]
fn deeply_nested_calls_are_refused_without_crashing() {
    // Small enough for the file size limit, deep enough for any thread's stack.
    let deep = "{x:".repeat(80_000);
    let in_url = sxcu::read(&file(&format!("https://files.example/{deep}"), "{json:url}"));
    assert_eq!(in_url.map(|_| ()).map_err(|e| e.message), Err("upload.syntax.tooDeep".to_string()));
    let in_header = json!({
        "RequestURL": "https://files.example/upload", "FileFormName": "file",
        "Headers": { "X-Value": deep }, "URL": "{json:url}"
    });
    assert!(sxcu::read(&in_header.to_string()).is_err(), "the deep header was accepted");
    assert!(sxcu::read(&file("https://files.example/upload", &deep)).is_err(), "the deep link was accepted");

    // Nesting as deep as a real template goes still reads.
    assert!(Template::parse("{base64:{random:{filename}|{base64:x}}}", Place::Request).is_ok());
}

/// The request is the one the file describes: a parameter, header or argument whose value is
/// empty is sent empty (hosts read such fields as switches), and a file name with `#`, `%`, `?`
/// or spaces fills the request URL percent-encoded, so it cannot cut the path or start a query.
#[test]
fn empty_values_are_sent_and_the_file_name_is_encoded_in_the_address() {
    let server = TestServer::start(|_| Reply::json(200, json!({ "url": "https://files.example/i/1.png" })));
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let id = ProviderId::new(providers::CUSTOM);
    let text = json!({
        "RequestURL": format!("{}/put/{{filename}}?name={{filename}}", server.origin()),
        "FileFormName": "file", "URL": "{json:url}",
        "Parameters": { "flag": "" }, "Headers": { "X-Switch": "" }, "Arguments": { "secret": "", "kind": "png" }
    });
    let imported = uploader.import_sxcu(&text.to_string(), |_| Ok(None)).expect("the file imports");
    // The form asks for no value it would then refuse.
    for key in ["parameters:flag", "headers:X-Switch", "arguments:secret"] {
        assert!(uploader.secret_status(&id, key).expect("the keychain answers"), "{key} has no value");
    }
    let values: Value = serde_json::to_value(&imported.values).expect("values serialize");
    let confirmed = [uploader.consent_key(&id, Some(&values)).expect("a consent key")];
    let stored = Stored { values: Some(&values), confirmed: &confirmed };
    let pending = uploader
        .begin(&id, stored, UploadData::Bytes(b"png".to_vec().into()), "Issue #42 50%?.png", "image/png")
        .expect("an admitted upload");
    uploader.run(pending, &|_| {}).expect("the upload went through");

    let requests = server.requests();
    let request = requests.first().expect("one request");
    let name = "Issue%20%2342%2050%25%3F.png";
    assert_eq!(request.target, format!("/put/{name}?name={name}&flag="));
    assert_eq!(request.header("x-switch"), Some(""));
    let body = String::from_utf8_lossy(&request.body);
    assert!(body.contains("name=\"secret\"\r\n\r\n\r\n"), "the empty argument was not sent: {body}");
    assert!(body.contains("name=\"kind\"\r\n\r\npng\r\n"));
    assert!(body.contains("filename=\"Issue #42 50%?.png\""), "the form lost the file's own name: {body}");
}

/// An import that fails halfway, in the keychain or while the settings are saved, leaves the
/// values of the old configuration as they were.
#[test]
fn a_failed_import_keeps_the_old_secrets() {
    let store = keyring_core::mock::Store::new().expect("the mock keychain");
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(store.clone()),
        HttpClient::for_tests(),
    );
    let entry = |key: &str| store.build("com.aenzenith.glimpsfy.upload.custom", key, None).expect("a mock entry");
    let sxcu = |headers: Value| {
        json!({ "RequestURL": "https://files.example/upload", "FileFormName": "file",
                "Headers": headers, "URL": "{json:url}" })
        .to_string()
    };
    let old = uploader
        .import_sxcu(&sxcu(json!({ "A-Token": "old-a", "Z-Old": "old-z" })), |_| Ok(None))
        .expect("the first file imports");
    let old = serde_json::to_value(&old.values).expect("values serialize");
    let intact = || {
        assert_eq!(entry("headers:A-Token").get_password().expect("the shared name"), "old-a");
        assert_eq!(entry("headers:Z-Old").get_password().expect("the old name"), "old-z");
        assert!(entry("headers:B-New").get_password().is_err(), "a new value stayed behind");
    };

    // The keychain refuses the second value of the new file.
    let refused = entry("headers:B-New");
    let cred: &keyring_core::mock::Cred = refused.as_any().downcast_ref().expect("a mock credential");
    cred.set_error(keyring_core::Error::Invalid("value".into(), "refused".into()));
    let new = sxcu(json!({ "A-Token": "new-a", "B-New": "new-b" }));
    let failed = uploader.import_sxcu(&new, |_| panic!("the settings were saved"));
    assert!(matches!(failed, Err(UploadError::Keychain(_))), "{failed:?}");
    intact();

    // The settings file cannot be written.
    let failed = uploader.import_sxcu(&new, |_| Err(std::io::Error::other("disk full").into()));
    assert!(matches!(failed, Err(UploadError::Io(_))), "{failed:?}");
    intact();

    // The settings file cannot be written and the keychain refuses the earlier value back: the
    // answer is no longer the disk's alone but names the row whose value is gone.
    let failed = uploader.import_sxcu(&new, |_| {
        let held = entry("headers:A-Token");
        let cred: &keyring_core::mock::Cred = held.as_any().downcast_ref().expect("a mock credential");
        cred.set_error(keyring_core::Error::Invalid("value".into(), "refused".into()));
        Err(std::io::Error::other("disk full").into())
    });
    assert!(matches!(&failed, Err(UploadError::Keychain(reason)) if reason.contains("headers:A-Token")), "{failed:?}");
    assert!(entry("headers:B-New").get_password().is_err(), "a new value stayed behind");

    uploader.import_sxcu(&new, |_| Ok(Some(old.clone()))).expect("the new file imports");
    assert_eq!(entry("headers:A-Token").get_password().expect("replaced"), "new-a");
    assert!(entry("headers:Z-Old").get_password().is_err(), "the dropped name kept its value");
}

/// A token in the request URL's query goes to the keychain with the parameters and out of the
/// address the settings keep, a token inside a template call too, whose call moves with it; a name
/// that a call builds refuses the file.
#[test]
fn the_query_of_the_request_url_leaves_the_settings() {
    let url = "https://files.example/upload?key=abc%7B123&name=a+{filename}&token={base64:supersecret}";
    let imported = sxcu::read(&file(url, "{json:url}")).expect("the file reads");
    let values = serde_json::to_value(&imported.values).expect("values serialize");
    assert_eq!(values["requestUrl"], "https://files.example/upload");
    assert_eq!(values["parameters"], json!(["key", "name", "token"]));
    let expected = [("key", "abc\\{123"), ("name", "a {filename}"), ("token", "{base64:supersecret}")];
    let expected: Vec<_> = expected.iter().map(|(n, v)| (format!("parameters:{n}"), v.to_string())).collect();
    assert_eq!(imported.secrets, expected);
    for token in ["abc", "supersecret"] {
        assert!(!values.to_string().contains(token), "the token is in the settings: {values}");
    }

    // A query that cannot leave whole, in its order and with every value, refuses the file.
    for (url, reason) in [
        ("https://files.example/upload?{base64:supersecret}=1", "upload.sxcu.templateQueryName"),
        ("https://files.example/upload?=supersecret", "upload.sxcu.namelessQuery"),
        ("https://files.example/upload?t=a&t=a", "upload.sxcu.repeatedQuery"),
        ("https://files.example/upload?t=a&T=b", "upload.sxcu.repeatedQuery"),
        ("https://files.example/upload?t=x&raw", "upload.sxcu.queryOrder"),
    ] {
        let refused = sxcu::read(&file(url, "{json:url}"));
        assert!(matches!(&refused, Err(e) if e.message == reason), "{url}: {refused:?}");
    }
    let twice = json!({ "RequestURL": "https://files.example/upload?t=a", "FileFormName": "file",
                        "Parameters": { "t": "a" }, "URL": "{json:url}" });
    let refused = sxcu::read(&twice.to_string());
    assert!(matches!(&refused, Err(e) if e.message == "upload.sxcu.repeatedQuery"), "{refused:?}");
}

/// A pair moved out of the address reaches the host as the address itself sent it: in its place
/// among the others, and with a call's text, `{base64:{filename}}` included, encoded the same way.
#[test]
fn a_moved_query_sends_the_request_the_address_sent() {
    let server = TestServer::start(|_| Reply::json(200, json!({ "url": "https://files.example/i/1.png" })));
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let id = ProviderId::new(providers::CUSTOM);
    let send = |values: &Value| {
        let confirmed = [uploader.consent_key(&id, Some(values)).expect("a consent key")];
        let stored = Stored { values: Some(values), confirmed: &confirmed };
        let pending = uploader
            .begin(&id, stored, UploadData::Bytes(b"png".to_vec().into()), "Issue #42 50%?.png", "image/png")
            .expect("an admitted upload");
        uploader.run(pending, &|_| {}).expect("the upload went through");
    };
    let address = format!("{}/up?t=x&sig={{base64:{{filename}}}}&f={{filename}}", server.origin());

    // Typed in, the whole address stays in the settings.
    send(&json!({ "requestUrl": address, "urlTemplate": "{json:url}" }));
    let imported = uploader.import_sxcu(&file(&address, "{json:url}"), |_| Ok(None)).expect("the file imports");
    let values = serde_json::to_value(&imported.values).expect("values serialize");
    assert_eq!(values["requestUrl"], format!("{}/up", server.origin()));
    assert_eq!(values["parameters"], json!(["t", "sig", "f"]));
    send(&values);

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].target, requests[0].target, "the moved query changed the request");
    assert!(requests[0].target.contains("&f=Issue%20%2342%2050%25%3F.png"), "{}", requests[0].target);
}

/// An upload reads the settings and the keychain while no import runs. With an import halfway,
/// between its keychain writes and its settings save, the upload's snapshot waits for the import
/// to end, so the old host never receives the new host's token.
#[test]
fn an_upload_never_pairs_one_hosts_address_with_anothers_token() {
    let uploader = Uploader::new(
        glimpsfy_upload::builtin_providers(),
        SecretStore::with_store(keyring_core::mock::Store::new().expect("the mock keychain")),
        HttpClient::for_tests(),
    );
    let id = ProviderId::new(providers::CUSTOM);
    let host = |name: &str, token: &str| {
        json!({ "RequestURL": format!("https://{name}/upload"), "FileFormName": "file",
                "Headers": { "Authorization": token }, "URL": "{json:url}" })
        .to_string()
    };
    let first = uploader.import_sxcu(&host("a.example", "token-a"), |_| Ok(None)).expect("the first file imports");
    let settings = std::sync::Mutex::new(serde_json::to_value(&first.values).expect("values serialize"));

    std::thread::scope(|scope| {
        let (inside, waited) = std::sync::mpsc::channel();
        let (uploader, settings) = (&uploader, &settings);
        scope.spawn(move || {
            uploader
                .import_sxcu(&host("b.example", "token-b"), |values| {
                    inside.send(()).expect("the reader listens");
                    // Long enough for the reader to run, if nothing held it back.
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    let values = serde_json::to_value(values).expect("values serialize");
                    Ok(Some(std::mem::replace(&mut *settings.lock().expect("the settings"), values)))
                })
                .expect("the second file imports");
        });
        waited.recv().expect("the import reached its save");
        let snapshot = uploader.snapshot();
        let values = settings.lock().expect("the settings").clone();
        let provider = uploader.provider(&id).expect("the custom provider");
        let config = uploader.config(provider.as_ref(), Some(&values)).expect("a configuration");
        drop(snapshot);
        let token = config.secrets.get("headers:Authorization").map(|secret| secret.expose().to_string());
        assert_eq!(values["requestUrl"], "https://b.example/upload");
        assert_eq!(token.as_deref(), Some("token-b"));
    });
}
