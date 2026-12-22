//! Values that a request carries for the server alone. What helps to debug
//! stays: the names, the scheme and how long a value is. A value is known by
//! its name, so a secret under an ordinary name is shown.

/// Hidden wherever they occur in a name.
const PARTS: &[&str] = &[
    "cookie",
    "token",
    "secret",
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "credential",
    "apikey",
    "accesskey",
    "privatekey",
    "session",
    "signature",
    "csrf",
    "xsrf",
    "jwt",
];

/// Too short to look for inside of other words.
const WORDS: &[&str] = &["pass", "pwd", "pin", "otp", "sid", "sig"];

fn hides(name: &str) -> bool {
    // `%5B` is a bracket, and no part of the word after it.
    let mut plain = String::new();
    let mut before = ' ';
    let mut chars = name.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            chars.nth(1);
            plain.push(' ');
        } else if c.is_alphanumeric() {
            if c.is_uppercase() && before.is_lowercase() {
                plain.push(' ');
            }
            plain.extend(c.to_lowercase());
        } else {
            plain.push(' ');
        }
        before = c;
    }
    let words: Vec<_> = plain.split_whitespace().collect();
    let joined = words.concat();
    let auth = joined.contains("auth") && !joined.replace("authoriz", "").contains("author");
    auth || PARTS.iter().any(|part| joined.contains(part))
        || words.iter().any(|word| WORDS.contains(word))
        // `api_key`, but not the `key` of an ordinary pair.
        || words.len() > 1 && words.last() == Some(&"key")
}

fn hidden(value: &str) -> String {
    format!("[hidden, {} characters]", value.chars().count())
}

/// The value of a header.
pub(super) fn header(name: &str, value: &str) -> String {
    let lower = name.to_ascii_lowercase();
    if matches!(
        &*lower,
        ":path" | "referer" | "location" | "content-location"
    ) {
        return address(value);
    }
    // These only name the server and what it wants.
    let known = lower == ":authority" || lower.ends_with("-authenticate");
    if known || !hides(&lower) {
        return value.to_owned();
    }
    if lower.contains("cookie") {
        let set = lower.starts_with("set-");
        return value
            .split(if set { '\n' } else { ';' })
            .map(|cookie| {
                // Only the first pair of Set-Cookie is a value. The rest says how it is kept.
                let (pair, rest) = match cookie.split_once(';') {
                    Some((pair, rest)) => (pair, format!(";{rest}")),
                    None => (cookie, String::new()),
                };
                match pair.trim().split_once('=') {
                    Some((name, value)) => format!("{name}={}{rest}", hidden(value)),
                    None => hidden(pair),
                }
            })
            .collect::<Vec<_>>()
            .join("; ");
    }
    match value.split_once(' ') {
        Some((scheme, rest))
            if lower.ends_with("authorization")
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-') =>
        {
            format!("{scheme} {}", hidden(rest))
        }
        _ => hidden(value),
    }
}

/// Pairs of `name=value`, as in a form or behind the `?` of an address.
fn pairs(text: &str, ends: &[char], alone: bool) -> String {
    let pair = |pair: &str| match pair.split_once('=') {
        Some((name, value)) if !value.trim_end().is_empty() => {
            // Services take their keys as `?key=` too.
            if hides(name) || alone && name.eq_ignore_ascii_case("key") {
                let end = &value[value.trim_end().len()..];
                format!("{name}={}{end}", hidden(value.trim_end()))
            } else {
                pair.to_owned()
            }
        }
        _ => pair.to_owned(),
    };
    text.split_inclusive(ends)
        .map(|part| {
            let body = part.trim_end_matches(ends);
            pair(body) + &part[body.len()..]
        })
        .collect()
}

/// An address without the values of its query and of what follows `#`.
pub(super) fn address(url: &str) -> String {
    match url.find(['?', '#']) {
        Some(at) => url[..at].to_owned() + &pairs(&url[at..], &['&', '?', '#', ';'], true),
        None => url.to_owned(),
    }
}

/// What a request sent: JSON, the parts of a form, or pairs.
pub(super) fn body(text: &str) -> String {
    let start = text.trim_start();
    if start.starts_with(['{', '[']) {
        json(text)
    } else if start.starts_with("--") && text.contains("form-data") {
        parts(text)
    } else {
        pairs(text, &['&', '\n'], false)
    }
}

/// Each part has headers, an empty line and a value up to the next boundary.
fn parts(text: &str) -> String {
    let boundary = text.trim_start().lines().next().unwrap_or_default();
    let mut out = String::new();
    // Whether the value of this part is a secret, and its length so far.
    let (mut secret, mut inside, mut length) = (false, false, 0);
    for line in text.split_inclusive('\n') {
        let plain = line.trim_end_matches(['\r', '\n']);
        if plain.starts_with(boundary) {
            if inside && secret {
                out += &format!("[hidden, {length} characters]\n");
            }
            (secret, inside, length) = (false, false, 0);
        } else if inside && secret {
            length += plain.chars().count();
            continue;
        } else if plain.is_empty() {
            inside = true;
        } else if !inside
            && plain
                .to_ascii_lowercase()
                .starts_with("content-disposition")
        {
            let mut fields = plain.split(';').map(str::trim);
            let name = fields.find_map(|field| field.strip_prefix("name="));
            secret = name.is_some_and(hides);
        }
        out += line;
    }
    if inside && secret {
        out += &format!("[hidden, {length} characters]");
    }
    out
}

/// The end of the string that starts at the quote `at`, behind its quote.
fn string(text: &str, at: usize) -> usize {
    let mut escaped = false;
    for (i, b) in text.bytes().enumerate().skip(at + 1) {
        match b {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => return i + 1,
            _ => {}
        }
    }
    text.len()
}

/// The text stays as it was sent, also where it is no valid JSON.
fn json(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::new();
    // Lists and objects around this place, and how many hold a secret.
    let (mut depth, mut from) = (0usize, None);
    // The value that comes next belongs to a name that hides it.
    let mut next = false;
    let mut at = 0;
    while at < bytes.len() {
        let covers = next || from.is_some();
        let end = match bytes[at] {
            b'"' => {
                let end = string(text, at);
                let said = &text[at..end];
                let name = text[end..].trim_start().starts_with(':');
                if name && from.is_none() {
                    next = hides(said);
                } else if covers && !name {
                    let value = said.trim_matches('"');
                    out += &format!("\"{}\"", hidden(value));
                    next = false;
                    at = end;
                    continue;
                }
                end
            }
            b'{' | b'[' => {
                depth += 1;
                if next {
                    from = from.or(Some(depth));
                    next = false;
                }
                at + 1
            }
            b'}' | b']' => {
                if from == Some(depth) {
                    from = None;
                }
                depth = depth.saturating_sub(1);
                next = false;
                at + 1
            }
            b',' => {
                next = false;
                at + 1
            }
            b'-' | b'0'..=b'9' if covers => {
                let rest = &text[at..];
                let long = rest.find([',', '}', ']', ' ', '\n', '\r', '\t']);
                let end = at + long.unwrap_or(rest.len());
                out += &hidden(&text[at..end]);
                next = false;
                at = end;
                continue;
            }
            // Outside of strings only a damaged text has other characters.
            _ => at + text[at..].chars().next().map_or(1, char::len_utf8),
        };
        out += &text[at..end];
        at = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_keeps_only_what_helps() {
        assert_eq!(header("accept", "text/html"), "text/html");
        assert_eq!(
            header("Authorization", "Bearer abc.def"),
            "Bearer [hidden, 7 characters]"
        );
        assert_eq!(header("authorization", "abcdef"), "[hidden, 6 characters]");
        assert_eq!(
            header("Cookie", "sid=abc; theme=dark"),
            "sid=[hidden, 3 characters]; theme=[hidden, 4 characters]"
        );
        assert_eq!(
            header("set-cookie", "sid=abc; Path=/; HttpOnly"),
            "sid=[hidden, 3 characters]; Path=/; HttpOnly"
        );
        assert_eq!(
            header("WWW-Authenticate", "Bearer realm=a"),
            "Bearer realm=a"
        );
        for name in [
            "X-Api-Key",
            "x-csrf-token",
            "X-Amz-Security-Token",
            "Ocp-Apim-Subscription-Key",
        ] {
            assert!(!header(name, "s3cret").contains("s3cret"), "{name}");
        }
        assert_eq!(
            header("Referer", "http://a/?token=abc"),
            "http://a/?token=[hidden, 3 characters]"
        );
    }

    #[test]
    fn names_tell_a_secret_from_an_ordinary_value() {
        for name in [
            "password",
            "newPassword",
            "user[pwd]",
            "user%5Bpass%5D",
            "refresh_token",
            "clientSecret",
            "api_key",
            "oauth",
            "authorization",
            "otp",
        ] {
            assert!(hides(name), "{name}");
        }
        for name in [
            "author",
            "co-authors",
            "key",
            "compass",
            "footprint",
            "spin",
            "q",
            "design",
        ] {
            assert!(!hides(name), "{name}");
        }
    }

    #[test]
    fn an_address_keeps_its_ordinary_parameters() {
        assert_eq!(
            address("http://a/token=b?q=x&access_token=abc&key=k1#id_token=de&n=1"),
            "http://a/token=b?q=x&access_token=[hidden, 3 characters]\
             &key=[hidden, 2 characters]#id_token=[hidden, 2 characters]&n=1"
        );
        assert_eq!(address("http://a/?token=&q"), "http://a/?token=&q");
    }

    #[test]
    fn a_form_hides_its_secrets_only() {
        assert_eq!(
            body("user=ann&password=a%26b&next=%2F"),
            "user=ann&password=[hidden, 5 characters]&next=%2F"
        );
        assert_eq!(
            body("user=ann\r\npwd=abc\r\n"),
            "user=ann\r\npwd=[hidden, 3 characters]\r\n"
        );
        let form = "--x1\r\nContent-Disposition: form-data; name=\"user\"\r\n\r\nann\r\n\
                    --x1\r\nContent-Disposition: form-data; name=\"password\"\r\n\r\n\
                    one\r\ntwo\r\n--x1--\r\n";
        let shown = body(form);
        assert!(shown.contains("\r\nann\r\n") && shown.ends_with("--x1--\r\n"));
        assert!(shown.contains("[hidden, 6 characters]\n--x1--"), "{shown}");
        assert!(!shown.contains("one") && !shown.contains("two"), "{shown}");
        assert_eq!(body("just words"), "just words");
    }

    #[test]
    fn json_stays_as_it_was_sent_around_its_secrets() {
        let same = r#"{"q": 1, "author":"ann" ,"list":["a",{"b":null}], "é": "{"}"#;
        assert_eq!(body(same), same);
        assert_eq!(
            body(r#"{"user":"ann", "password" : "a\"b,}", "pin":1234,"n":2}"#),
            r#"{"user":"ann", "password" : "[hidden, 6 characters]", "pin":[hidden, 4 characters],"n":2}"#
        );
        // Everything below such a name, and nothing after it.
        assert_eq!(
            body(r#"[{"credentials":{"id":"abc","more":["d"]},"id":"e"}]"#),
            r#"[{"credentials":{"id":"[hidden, 3 characters]","more":["[hidden, 1 characters]"]},"id":"e"}]"#
        );
        // Cut off in the middle.
        assert_eq!(
            body(r#"{"token":"abc"#),
            r#"{"token":"[hidden, 3 characters]""#
        );
        assert_eq!(
            body(r#"{"token":true,"x":"y"}"#),
            r#"{"token":true,"x":"y"}"#
        );
    }
}
