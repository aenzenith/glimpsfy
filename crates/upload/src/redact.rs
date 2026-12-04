//! Finds the secrets of one call in what a host sends back: in its error text, to cut them out,
//! and in its links, to refuse them.
//!
//! In error text, a host may quote a value in another form than the one it received, so a match
//! does not need the exact text. Each character of a secret may also stand percent-encoded (hex
//! digits in either case, mixed within one value: `ab%2Fc%2bd`), as `+` for a space (form
//! encoding), or escaped the way a JSON string escapes it (`\/`, `\"`, `\u00e9`, a surrogate
//! pair beyond the BMP). The forms may mix within one value, as a host that re-encodes only some
//! characters writes it. Every value the request carried counts there.
//!
//! In a link only credentials count ([`credential_name`]), and each part of the link is decoded
//! before it is read ([`link_carries`]).

use std::cmp::Reverse;

/// A secret shorter than this, in bytes, is not cut out of a sentence: `abc` or `1` stands inside
/// other words too, so a host text that quotes one is dropped whole instead ([`Secrets::cut`]).
const SHORTEST_SECRET: usize = 4;

/// A word of a secret at least this many bytes long is looked for on its own too. Hosts often
/// quote a token without the scheme in front of it (`Bearer`, `Basic`), and words of this length
/// are tokens rather than schemes.
const SHORTEST_WORD: usize = 8;

/// The text that takes a secret's place.
const MASK: &str = "•••";

/// The secrets of one call, as they are looked for in a host's text.
pub(crate) struct Secrets {
    /// Cut out wherever they stand, longest first.
    long: Vec<Vec<char>>,
    /// Found only as a word of their own, where they make the whole text go.
    short: Vec<Vec<char>>,
}

impl Secrets {
    pub(crate) fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Secrets {
        let (mut long, mut short) = (Vec::new(), Vec::new());
        for value in values {
            if value.is_empty() {
                continue;
            }
            if value.len() < SHORTEST_SECRET {
                add(&mut short, value);
                continue;
            }
            add(&mut long, value);
            for word in value.split_whitespace().filter(|word| word.len() >= SHORTEST_WORD && *word != value) {
                add(&mut long, word);
            }
        }
        long.sort_by_key(|secret| Reverse(secret.len()));
        Secrets { long, short }
    }

    /// `text` with every long secret cut out, or `None` when a short secret stands in it as a word
    /// of its own: it cannot be cut without cutting every other word that holds the same letters,
    /// so the caller drops the text.
    pub(crate) fn cut(&self, text: &str) -> Option<String> {
        if self.short.iter().any(|secret| stands_alone(text, secret)) {
            return None;
        }
        Some(self.mask(text))
    }

    /// `text` with every long secret replaced by `•••`; short secrets are left as they are.
    pub(crate) fn mask(&self, text: &str) -> String {
        if self.long.is_empty() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let (mut copied, mut at) = (0, 0);
        while at < text.len() {
            // The leftmost match, and of the matches there the longest, so no rest of one stays.
            match self.long.iter().filter_map(|secret| ends(text, at, secret).into_iter().max()).max() {
                Some(end) => {
                    out.push_str(&text[copied..at]);
                    out.push_str(MASK);
                    (copied, at) = (end, end);
                }
                None => at += text[at..].chars().next().map_or(1, char::len_utf8),
            }
        }
        out.push_str(&text[copied..]);
        out
    }
}

fn add(list: &mut Vec<Vec<char>>, value: &str) {
    let chars: Vec<char> = value.chars().collect();
    if !list.contains(&chars) {
        list.push(chars);
    }
}

/// Whether `secret` stands in `text` with no letter or digit right before or after it. A
/// neighbour is read both as written and as the escape that ends or starts there stands for: in
/// `%22xy%22` the `2` of `%22` is a quote, so `xy` stands alone.
fn stands_alone(text: &str, secret: &[char]) -> bool {
    text.char_indices()
        .any(|(at, _)| edge(&before(text, at)) && ends(text, at, secret).into_iter().any(|end| edge(&after(text, end))))
}

/// Whether the text ends here, or one reading of the neighbour is not a letter or digit.
fn edge(neighbours: &[char]) -> bool {
    neighbours.is_empty() || neighbours.iter().any(|c| !c.is_alphanumeric())
}

/// The character before `at` as written, and the one each escape that ends at `at` stands for.
fn before(text: &str, at: usize) -> Vec<char> {
    let bytes = text.as_bytes();
    let mut found: Vec<char> = text[..at].chars().next_back().into_iter().collect();
    let mut run = Vec::new();
    let mut p = at;
    while run.len() < 4 && p >= 3 {
        let Some(byte) = percent_byte(bytes, p - 3) else { break };
        run.insert(0, byte);
        p -= 3;
    }
    found.extend((1..=run.len()).find_map(|k| one_char(&run[run.len() - k..])));
    if let Some(unit) = at.checked_sub(6).and_then(|p| unicode_escape(bytes, p)) {
        let high = at.checked_sub(12).and_then(|p| unicode_escape(bytes, p));
        found.extend(match high {
            Some(high) if (0xDC00..0xE000).contains(&unit) => {
                char::decode_utf16([high, unit]).next().and_then(|c| c.ok())
            }
            _ => char::from_u32(unit.into()),
        });
    }
    if at >= 2 && bytes[at - 2] == b'\\' {
        found.extend(short_escape(bytes[at - 1]));
    }
    found
}

/// The character at `end` as written, and the one each escape that starts at `end` stands for.
fn after(text: &str, end: usize) -> Vec<char> {
    let bytes = text.as_bytes();
    let mut found: Vec<char> = text[end..].chars().next().into_iter().collect();
    let mut run = Vec::new();
    while run.len() < 4 {
        let Some(byte) = percent_byte(bytes, end + 3 * run.len()) else { break };
        run.push(byte);
    }
    found.extend((1..=run.len()).find_map(|k| one_char(&run[..k])));
    if let Some(unit) = unicode_escape(bytes, end) {
        found.extend(match unicode_escape(bytes, end + 6) {
            Some(low) if (0xD800..0xDC00).contains(&unit) => {
                char::decode_utf16([unit, low]).next().and_then(|c| c.ok())
            }
            _ => char::from_u32(unit.into()),
        });
    }
    if bytes.get(end) == Some(&b'\\') {
        found.extend(bytes.get(end + 1).and_then(|&escape| short_escape(escape)));
    }
    found
}

/// The one character `bytes` spell in UTF-8, if they spell exactly one.
fn one_char(bytes: &[u8]) -> Option<char> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut chars = text.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// Every byte offset where `secret`, in any mix of its forms, ends when it starts at `at`.
fn ends(text: &str, at: usize, secret: &[char]) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut positions = vec![at];
    for &c in secret {
        let mut next: Vec<usize> = Vec::new();
        for &p in &positions {
            for end in forms_at(bytes, p, c) {
                if !next.contains(&end) {
                    next.push(end);
                }
            }
        }
        if next.is_empty() {
            return next;
        }
        positions = next;
    }
    positions
}

/// Where `c` ends when one of its forms starts at `p`.
fn forms_at(bytes: &[u8], p: usize, c: char) -> Vec<usize> {
    let mut ends = Vec::new();
    let Some(&first) = bytes.get(p) else { return ends };
    let mut buffer = [0u8; 4];
    let raw = c.encode_utf8(&mut buffer).as_bytes();
    if bytes[p..].starts_with(raw) {
        ends.push(p + raw.len());
    }
    match first {
        b'%' => {
            let mut q = p;
            if raw.iter().all(|&byte| {
                let found = percent_byte(bytes, q) == Some(byte);
                q += 3;
                found
            }) {
                ends.push(q);
            }
        }
        b'+' if c == ' ' => ends.push(p + 1),
        b'\\' => ends.extend(json_escape_end(bytes, p, c)),
        _ => {}
    }
    ends
}

/// The byte a `%xx` triplet at `p` stands for, hex digits in either case.
fn percent_byte(bytes: &[u8], p: usize) -> Option<u8> {
    if bytes.get(p) != Some(&b'%') {
        return None;
    }
    u8::from_str_radix(hex(bytes.get(p + 1..p + 3)?)?, 16).ok()
}

/// The two-character JSON escapes: the letter after the backslash and what it stands for.
const SHORT_ESCAPES: [(u8, char); 8] = [
    (b'"', '"'),
    (b'\\', '\\'),
    (b'/', '/'),
    (b'b', '\u{8}'),
    (b'f', '\u{c}'),
    (b'n', '\n'),
    (b'r', '\r'),
    (b't', '\t'),
];

/// What the escape `\<letter>` stands for.
fn short_escape(letter: u8) -> Option<char> {
    SHORT_ESCAPES.iter().find(|(l, _)| *l == letter).map(|(_, c)| *c)
}

/// Where a JSON escape of `c` that starts at `p` ends.
fn json_escape_end(bytes: &[u8], p: usize, c: char) -> Option<usize> {
    if SHORT_ESCAPES.iter().any(|&(letter, stands)| stands == c && bytes.get(p + 1) == Some(&letter)) {
        return Some(p + 2);
    }
    let mut units = [0u16; 2];
    let mut q = p;
    for &unit in c.encode_utf16(&mut units).iter() {
        if unicode_escape(bytes, q)? != unit {
            return None;
        }
        q += 6;
    }
    Some(q)
}

/// The UTF-16 unit a `\uXXXX` escape at `p` stands for, hex digits in either case.
fn unicode_escape(bytes: &[u8], p: usize) -> Option<u16> {
    if bytes.get(p..p + 2)? != b"\\u" {
        return None;
    }
    u16::from_str_radix(hex(bytes.get(p + 2..p + 6)?)?, 16).ok()
}

/// Hex digits as text; `from_str_radix` alone would take a sign too.
fn hex(digits: &[u8]) -> Option<&str> {
    digits.iter().all(u8::is_ascii_hexdigit).then(|| std::str::from_utf8(digits).ok()).flatten()
}

// ------------------------------------------------------------------------------------ links

/// Words in a parameter's name that make its value a credential.
const CREDENTIAL_WORDS: [&str; 12] =
    ["token", "key", "secret", "auth", "pass", "sig", "session", "credential", "bearer", "cookie", "jwt", "access"];

/// Whether a value sent under this parameter or argument name is a credential (`api_key`,
/// `X-Auth`, `sessionid`). A value under another name (a folder, a format, `file`) is public: the
/// custom form keeps every value in the keychain, yet a host may well repeat such a value in the
/// link it gives, and that link is fine.
pub(crate) fn credential_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    CREDENTIAL_WORDS.iter().any(|word| name.contains(word))
}

/// A credential at least this many bytes long is looked for anywhere in a part of a link. A
/// shorter one counts only as a whole path segment or a whole query value, since inside a longer
/// word (or a parameter's name) it would refuse links that never carried it.
const SHORTEST_LINK_MATCH: usize = 8;

/// Whether `link` carries one of `credentials`. The link is read part by part, each decoded the
/// way the part is encoded (percent escapes in either case, up to three layers deep, `+` in the
/// query), so an escape cannot hide a credential and a parameter's name cannot pass for its value.
pub(crate) fn link_carries(link: &str, credentials: &[&str]) -> bool {
    let forms: Vec<String> = credentials.iter().filter(|c| !c.is_empty()).flat_map(|c| link_forms(c)).collect();
    if forms.is_empty() {
        return false;
    }
    let parts = LinkParts::read(link);
    forms.iter().any(|form| {
        if form.len() >= SHORTEST_LINK_MATCH {
            parts.texts.iter().any(|text| text.contains(form.as_str()))
        } else {
            parts.wholes.iter().any(|whole| whole == form)
        }
    })
}

/// A credential as a link may carry it: itself, each of its words long enough to be a token
/// (`Bearer <token>` gives the token, as in error text), and the Base64 of a long one, standard
/// and URL-safe, with and without padding, since a host may put an encoded key in a link.
fn link_forms(credential: &str) -> Vec<String> {
    let mut forms = vec![credential.to_string()];
    forms.extend(
        credential
            .split_whitespace()
            .filter(|word| word.len() >= SHORTEST_WORD && *word != credential)
            .map(str::to_string),
    );
    for form in forms.clone().iter().filter(|form| form.len() >= SHORTEST_LINK_MATCH) {
        let standard = crate::syntax::base64(form.as_bytes());
        let url_safe = standard.replace('+', "-").replace('/', "_");
        for encoded in [standard, url_safe] {
            forms.push(encoded.trim_end_matches('=').to_string());
            forms.push(encoded);
        }
    }
    forms
}

/// A link's parts, decoded.
struct LinkParts {
    /// Where a long credential is looked for: the user name and password, the host, the path, each
    /// query value and the fragment.
    texts: Vec<String>,
    /// What a short credential must be the whole of: the user name and password, each path
    /// segment, and each value of the query or of a fragment written like one.
    wholes: Vec<String>,
}

impl LinkParts {
    fn read(link: &str) -> LinkParts {
        let mut parts = LinkParts { texts: Vec::new(), wholes: Vec::new() };
        let Ok(url) = url::Url::parse(link) else {
            parts.add(link, false, true);
            return parts;
        };
        for user in [url.username(), url.password().unwrap_or_default()] {
            parts.add(user, false, true);
        }
        parts.texts.push(url.host_str().unwrap_or_default().to_string());
        parts.add(url.path(), false, false);
        for segment in url.path().split('/') {
            parts.add(segment, false, true);
        }
        parts.values(url.query().unwrap_or_default());
        if let Some(fragment) = url.fragment() {
            parts.add(fragment, false, false);
            parts.values(fragment);
        }
        parts
    }

    /// The values of a `name=value&…` text, and each word without `=` as a value of its own. A `+`
    /// is a space in a form but may be the value's own character, so both readings count.
    fn values(&mut self, query: &str) {
        for piece in query.split('&').filter(|piece| !piece.is_empty()) {
            let value = piece.split_once('=').map_or(piece, |(_, value)| value);
            for plus_is_space in [true, false] {
                self.add(value, plus_is_space, true);
            }
        }
    }

    /// Adds a part as each of its decoded layers (`%252F` is `%2F` once decoded and `/` twice).
    fn add(&mut self, raw: &str, plus_is_space: bool, whole: bool) {
        let mut layer = raw.to_string();
        for _ in 0..3 {
            let next = decode(&layer, plus_is_space);
            let done = next == layer;
            if whole {
                self.wholes.push(next.clone());
            }
            self.texts.push(next.clone());
            if done {
                break;
            }
            layer = next;
        }
    }
}

/// `text` with its percent escapes decoded, and `+` read as a space when `plus_is_space`.
pub(crate) fn decode(text: &str, plus_is_space: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut p = 0;
    while p < bytes.len() {
        match (bytes[p], percent_byte(bytes, p)) {
            (_, Some(byte)) => {
                out.push(byte);
                p += 3;
            }
            (b'+', None) if plus_is_space => {
                out.push(b' ');
                p += 1;
            }
            (byte, None) => {
                out.push(byte);
                p += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that writes a secret back in another encoding than the request's, or in a mix of
    /// encodings, still has it cut out: mixed-case percent triplets, a form-encoded space, JSON's
    /// `\/` and `\u` escapes and a surrogate pair.
    #[test]
    fn a_secret_is_cut_out_in_every_encoding_a_host_writes_back() {
        let secrets = Secrets::new(["ab/c+d é😀 token"]);
        for echo in [
            "ab/c+d é😀 token",
            "ab%2Fc%2bd%20%C3%A9%F0%9F%98%80%20token",
            "ab%2fc%2Bd+%c3%a9%f0%9f%98%80+token",
            "ab\\/c+d \\u00E9\\ud83d\\ude00 token",
            "ab\\/c%2Bd \\u00e9😀+token",
        ] {
            let text = format!("refused {echo} here");
            assert_eq!(secrets.cut(&text).as_deref(), Some("refused ••• here"), "{echo}");
        }
    }

    /// A secret too short to cut out of a sentence makes the whole text go when it stands there as
    /// a word of its own, and is left alone inside a longer word. Its neighbours are read decoded:
    /// a quote written `%22` or `\u0022` ends a word, though its last character is a digit.
    #[test]
    fn a_short_secret_in_the_text_drops_the_text() {
        let secrets = Secrets::new(["xy", "a1b"]);
        for text in [
            "bad value xy",
            "key=a1b rejected",
            "value \"x\\u0079\"",
            "rejected %22%78%79%22",
            "value \\u0022xy\\u0022",
        ] {
            assert_eq!(secrets.cut(text), None, "{text}");
        }
        assert_eq!(secrets.cut("the proxy refused").as_deref(), Some("the proxy refused"));
    }
}
