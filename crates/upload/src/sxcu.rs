//! Reads ShareX custom uploader files (`.sxcu`) into the custom HTTP provider's settings.
//!
//! The format is the one <https://getsharex.com/docs/custom-uploader> documents (read
//! 2026-11-16): `Name`, `DestinationType`, `RequestMethod`, `RequestURL`, `Parameters`, `Headers`,
//! `Body`, `Arguments`, `FileFormName`, `URL`, `DeletionURL` and `ErrorMessage`. Older files that
//! say `RequestType` and write `$json:…$` are read too.
//!
//! A file is refused when it could not upload a capture safely: a request URL that is not `http`
//! or `https` (or whose host is a template), a body that does not carry a file, a method without
//! a body, a header Glimpsfy must set itself, or a template call that would prompt the user, read
//! another input or parse XML (`syntax`). The values of parameters, headers and arguments often
//! hold tokens, so all of them go to the keychain; the settings keep only their names. A request
//! URL's query can hold a token too, written plainly or inside a call such as `{base64:…}`, so its
//! `name=value` pairs become parameters in their order (`take_query`). A query that cannot move
//! without changing the request or leaving a value behind refuses the file: a name that a template
//! call builds, a value without a name, a name that comes twice, or a bare word after a pair. A
//! request URL typed into Settings goes through the same `take_query` when it is saved.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::http::parse_http_url;
use crate::syntax::{Place, Template};
use crate::{pair_secret_key, FieldValue};

/// The custom provider's `pairs` rows, whose values live in the keychain.
pub const SECRET_PAIR_FIELDS: [&str; 3] = ["parameters", "headers", "arguments"];

/// The largest `.sxcu` file Glimpsfy reads.
pub const MAX_FILE_BYTES: usize = 256 * 1024;

/// Headers the HTTP client sets itself, and neither a file nor the form may.
const RESERVED_HEADERS: [&str; 5] = ["host", "content-length", "transfer-encoding", "connection", "content-type"];

/// Whether `name` is a header the HTTP client sets itself.
pub(crate) fn is_reserved_header(name: &str) -> bool {
    RESERVED_HEADERS.iter().any(|reserved| name.eq_ignore_ascii_case(reserved))
}

/// What a file gives the custom provider.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub values: BTreeMap<String, FieldValue>,
    /// Keychain keys (`headers:Authorization`) and their values.
    pub secrets: Vec<(String, String)>,
}

/// Why a file was refused. `message` is a key of `src/locales/*/upload.json`; `field` is the
/// custom provider's row it concerns.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message} ({field})")]
pub struct SxcuError {
    pub field: &'static str,
    pub message: String,
}

fn refuse(field: &'static str, message: &str) -> SxcuError {
    SxcuError { field, message: message.to_string() }
}

/// Reads a `.sxcu` file.
pub fn read(text: &str) -> Result<Imported, SxcuError> {
    if text.len() > MAX_FILE_BYTES {
        return Err(refuse("file", "upload.sxcu.tooLarge"));
    }
    let text = text.trim_start_matches('\u{feff}');
    let root: Map<String, Value> = match serde_json::from_str(text) {
        Ok(Value::Object(map)) => map,
        _ => return Err(refuse("file", "upload.sxcu.notJson")),
    };
    // ShareX writes PascalCase; hand-written files vary, so keys are read without case.
    let get = |name: &str| root.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v);
    let text_of = |name: &str| get(name).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();

    if get("RegexList").is_some() {
        return Err(refuse("urlTemplate", "upload.sxcu.legacyRegex"));
    }

    let destination = text_of("DestinationType");
    if !destination.is_empty() && !destination.contains("ImageUploader") && !destination.contains("FileUploader") {
        return Err(refuse("file", "upload.sxcu.destination"));
    }

    let method = {
        let method = text_of("RequestMethod");
        let method = if method.is_empty() { text_of("RequestType") } else { method };
        let method = if method.is_empty() { "POST".to_string() } else { method.to_ascii_uppercase() };
        if !["POST", "PUT", "PATCH"].contains(&method.as_str()) {
            return Err(refuse("method", "upload.sxcu.method"));
        }
        method
    };

    let request_url = text_of("RequestURL");
    check_request_url(&request_url).map_err(|message| refuse("requestUrl", message))?;
    Template::parse(&request_url, Place::Request).map_err(|e| refuse("requestUrl", e.message))?;

    let file_form_name = text_of("FileFormName");
    let body = match text_of("Body").to_ascii_lowercase().as_str() {
        "multipartformdata" => "multipart",
        "binary" => "binary",
        "" if !file_form_name.is_empty() => "multipart",
        _ => return Err(refuse("body", "upload.sxcu.body")),
    };
    if body == "multipart" && file_form_name.is_empty() {
        return Err(refuse("fileFormName", "upload.sxcu.fileFormName"));
    }

    let mut values = BTreeMap::new();
    let mut secrets = Vec::new();
    let name = text_of("Name");
    let name = if name.is_empty() {
        parse_http_url(&request_url).and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
    } else {
        name
    };
    values.insert("name".to_string(), FieldValue::Text(name));
    // The query's mistakes come before the file's parameters, as the address comes before them.
    split_query(&request_url).map_err(|message| refuse("requestUrl", message))?;
    values.insert("method".to_string(), FieldValue::Text(method));
    values.insert("body".to_string(), FieldValue::Text(body.to_string()));
    values.insert(
        "fileFormName".to_string(),
        FieldValue::Text(if file_form_name.is_empty() { "file".into() } else { file_form_name }),
    );

    for (field, source) in [("parameters", "Parameters"), ("headers", "Headers"), ("arguments", "Arguments")] {
        let mut names = Vec::new();
        if let Some(Value::Object(map)) = get(source) {
            for (key, value) in map {
                let key = key.trim().to_string();
                if key.is_empty() {
                    continue;
                }
                if field == "headers" && is_reserved_header(&key) {
                    return Err(refuse("headers", "upload.sxcu.reservedHeader"));
                }
                let value = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => return Err(refuse(field_name(field), "upload.sxcu.pairValue")),
                };
                Template::parse(&value, Place::Request).map_err(|e| refuse(field_name(field), e.message))?;
                // An empty value is kept too: hosts read such a field as a switch (0x0.st's
                // `secret`), and a name without a stored value is one the form asks for again.
                secrets.push((pair_secret_key(field, &key), value));
                names.push(key);
            }
        }
        if field == "parameters" {
            let kept = take_query(&request_url, &mut names, &mut secrets).map_err(|m| refuse("requestUrl", m))?;
            values.insert("requestUrl".to_string(), FieldValue::Text(kept));
        }
        values.insert(field.to_string(), FieldValue::Names(names));
    }

    for (field, source, fallback) in [
        ("urlTemplate", "URL", "{response}"),
        ("deletionUrlTemplate", "DeletionURL", ""),
        ("errorTemplate", "ErrorMessage", ""),
    ] {
        let template = modernize(&text_of(source));
        let template = if template.is_empty() { fallback.to_string() } else { template };
        Template::parse(&template, Place::Response).map_err(|e| refuse(field_name(field), e.message))?;
        values.insert(field.to_string(), FieldValue::Text(template));
    }

    Ok(Imported { values, secrets })
}

/// Moves the `name=value` pairs of a request URL's query (`split_query`) to a parameters row and
/// returns the URL without them: their names go before `names`, in the query's order, as the
/// request sends them, and their values go to `secrets` under their keychain keys. The `.sxcu`
/// import and a request URL saved from Settings both come here, so a typed token leaves the
/// settings file by the import's rules. A name has one value in the keychain (and the Credential
/// Manager reads names without case), so a name that comes twice, in the query or in the query
/// and `names`, is refused instead of sending one value fewer.
pub fn take_query(
    url: &str,
    names: &mut Vec<String>,
    secrets: &mut Vec<(String, String)>,
) -> Result<String, &'static str> {
    let (kept, query) = split_query(url)?;
    let mut moved: Vec<String> = Vec::new();
    let mut values = Vec::new();
    for (name, value) in query {
        let folded = name.to_lowercase();
        if moved.iter().chain(names.iter()).any(|taken| taken.to_lowercase() == folded) {
            return Err("upload.sxcu.repeatedQuery");
        }
        values.push((pair_secret_key("parameters", &name), value));
        moved.push(name);
    }
    names.splice(0..0, moved);
    secrets.extend(values);
    Ok(kept)
}

/// Whether saving `url` would move pairs out of its query, or could not move them all.
pub fn holds_query_pairs(url: &str) -> bool {
    !matches!(split_query(url), Ok((_, moved)) if moved.is_empty())
}

/// Why a request URL's query cannot leave the settings: a name there is built by a template call,
/// and a parameter's name is plain text in the settings.
const TEMPLATE_QUERY_NAME: &str = "upload.sxcu.templateQueryName";

/// Why a request URL's query cannot leave the settings: a value there has no name, and a parameter
/// needs one.
const NAMELESS_QUERY: &str = "upload.sxcu.namelessQuery";

/// Why a request URL's query cannot leave the settings unchanged: a word without a value follows
/// a pair, and the parameters, which the pairs become, come after all of the address's own query.
const QUERY_ORDER: &str = "upload.sxcu.queryOrder";

/// A request URL without the pairs taken out of its query, and those pairs as parameters.
pub type SplitQuery = (String, Vec<(String, String)>);

/// Takes the `name=value` pairs out of a request URL's query: the URL without them, and the pairs
/// as parameters in their order, their text decoded as the address carried it and written as
/// request templates. A value's template calls move with it unchanged, since a parameter is filled
/// and encoded as the address is (`Template::fill_address`), so `{filename}` and `{base64:…}` give
/// the host the same text. A word without `=` (and an empty `=`) stays, but only before every pair,
/// so the order holds; a value without a name and a name built by a template call are refused.
pub fn split_query(url: &str) -> Result<SplitQuery, &'static str> {
    let (marks, _) = scan(url);
    let end = marks.iter().find(|(_, c)| *c == '#').map_or(url.len(), |(at, _)| *at);
    let Some(start) = marks.iter().find(|(at, c)| *c == '?' && *at < end).map(|(at, _)| *at) else {
        return Ok((url.to_string(), Vec::new()));
    };
    let ampersands = marks.iter().filter(|(at, c)| *c == '&' && (start..end).contains(at)).map(|(at, _)| *at);
    let mut kept = Vec::new();
    let mut moved = Vec::new();
    let mut from = start + 1;
    for to in ampersands.chain([end]) {
        let piece = &url[from..to];
        from = to + 1;
        match query_pair(piece)? {
            Some(pair) => moved.push(pair),
            None if piece.is_empty() => {}
            None if !moved.is_empty() => return Err(QUERY_ORDER),
            None => kept.push(piece),
        }
    }
    if moved.is_empty() {
        return Ok((url.to_string(), moved));
    }
    let query = if kept.is_empty() { String::new() } else { format!("?{}", kept.join("&")) };
    Ok((format!("{}{query}{}", &url[..start], &url[end..]), moved))
}

/// A query piece as a parameter, or `None` when it stays in the address (a word without `=`, an
/// `=` with neither name nor value).
fn query_pair(piece: &str) -> Result<Option<(String, String)>, &'static str> {
    let (marks, calls) = scan(piece);
    let Some(equals) = marks.iter().find(|(_, c)| *c == '=').map(|(at, _)| *at) else {
        return if calls.is_empty() { Ok(None) } else { Err(TEMPLATE_QUERY_NAME) };
    };
    if calls.iter().any(|call| call.start < equals) {
        return Err(TEMPLATE_QUERY_NAME);
    }
    let name = decode(&unescape(&piece[..equals]));
    if name.trim().is_empty() {
        // A value without a name would stay in the address, and so in the settings.
        return if equals + 1 == piece.len() { Ok(None) } else { Err(NAMELESS_QUERY) };
    }
    let mut value = String::new();
    let mut from = equals + 1;
    for call in calls.iter().chain([&(piece.len()..piece.len())]) {
        for c in decode(&unescape(&piece[from..call.start])).chars() {
            if matches!(c, '{' | '}' | '|' | '\\') {
                value.push('\\');
            }
            value.push(c);
        }
        value.push_str(&piece[call.clone()]);
        from = call.end;
    }
    Ok(Some((name, value)))
}

/// A request template's own characters outside its escapes and calls, by byte offset, and the
/// byte ranges of its calls. Only `\{`, `\}`, `\|` and `\\` are escapes, as in `syntax`.
fn scan(text: &str) -> (Vec<(usize, char)>, Vec<std::ops::Range<usize>>) {
    let (mut marks, mut calls) = (Vec::new(), Vec::new());
    let (mut depth, mut opened) = (0usize, 0usize);
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' if chars.peek().is_some_and(|(_, next)| matches!(next, '{' | '}' | '|' | '\\')) => {
                chars.next();
            }
            '{' => {
                if depth == 0 {
                    opened = at;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    calls.push(opened..at + 1);
                }
            }
            _ if depth == 0 => marks.push((at, c)),
            _ => {}
        }
    }
    if depth > 0 {
        calls.push(opened..text.len());
    }
    (marks, calls)
}

/// A template's text without calls as it reads, its escapes undone.
fn unescape(text: &str) -> String {
    Template::parse(text, Place::Request).map_or_else(|_| text.to_string(), |template| template.fill(""))
}

/// Text of a query decoded: `%xx` is a byte and `+` a space.
fn decode(text: &str) -> String {
    // As the value of a pair without a name, the whole text is read, `=` signs and all; it holds
    // no `&`, which marks the pieces of the query.
    let query = format!("={text}");
    url::form_urlencoded::parse(query.as_bytes()).next().map(|(_, value)| value.into_owned()).unwrap_or_default()
}

fn field_name(field: &str) -> &'static str {
    match field {
        "parameters" => "parameters",
        "headers" => "headers",
        "arguments" => "arguments",
        "urlTemplate" => "urlTemplate",
        "deletionUrlTemplate" => "deletionUrlTemplate",
        _ => "errorTemplate",
    }
}

/// A request URL must be an absolute `http` or `https` address whose host is plain text, without
/// a user name or password, which the settings file would keep as plain text.
pub fn check_request_url(url: &str) -> Result<(), &'static str> {
    let lower = url.trim().to_ascii_lowercase();
    let rest =
        lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).ok_or("upload.issue.httpOnly")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err("upload.issue.userInfo");
    }
    if authority.is_empty() || authority.contains(['{', '}', '$']) {
        return Err("upload.issue.templateHost");
    }
    // The address must parse with a placeholder in place of every template call.
    let filled = Template::parse(url, Place::Request).map(|t| t.fill("file.png")).map_err(|e| e.message)?;
    parse_http_url(&filled).map(|_| ()).ok_or("upload.issue.httpOnly")
}

/// Turns the `$function:…$` calls of files from ShareX 13 and older into `{function:…}`.
fn modernize(template: &str) -> String {
    const LEGACY: [&str; 6] = ["$json:", "$xml:", "$regex:", "$header:", "$response$", "$filename$"];
    if !LEGACY.iter().any(|l| template.contains(l)) {
        return template.to_string();
    }
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('$') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('$') {
            Some(end) if after[..end].chars().next().is_some_and(|c| c.is_ascii_alphabetic()) => {
                out.push('{');
                out.push_str(&after[..end]);
                out.push('}');
                rest = &after[end + 1..];
            }
            _ => {
                out.push('$');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
