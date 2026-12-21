use anyhow::{Context, Result, ensure};

/// Validate a loopback HTTP URL and return its exact host and optional port for confirmation.
pub fn validate_preview(url: &str) -> Result<&str> {
    ensure!(
        url.len() <= 2048 && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\'),
        "preview URL must be at most 2048 visible ASCII characters without backslashes"
    );
    let (authority, suffix) = split_local(url)?;
    ensure!(
        valid_suffix(suffix),
        "invalid preview path, query or fragment"
    );
    Ok(authority)
}

/// Only the origin is needed to identify a live tab's server. Never persist its route.
pub fn tab_origin(url: &str) -> Result<&str> {
    ensure!(
        url.len() <= 32768 && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\'),
        "expected a visible ASCII tab URL up to 32768 bytes without backslashes"
    );
    let (_, suffix) = split_local(url)?;
    let origin = &url[..url.len() - suffix.len()];
    ensure!(origin.len() <= 2048, "invalid tab origin");
    Ok(origin)
}

fn split_local(url: &str) -> Result<(&str, &str)> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .context("preview URL must start with http:// or https://")?;
    let (authority, suffix) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let port = ["127.0.0.1", "[::1]", "localhost"]
        .into_iter()
        .find_map(|host| authority.strip_prefix(host))
        .context("preview host must be 127.0.0.1, [::1] or localhost")?;
    ensure!(
        port.is_empty()
            || port.strip_prefix(':').is_some_and(|digits| {
                digits.bytes().all(|b| b.is_ascii_digit())
                    && digits.parse::<u16>().is_ok_and(|n| n > 0)
            }),
        "expected a loopback host with an optional port from 1 to 65535"
    );
    Ok((authority, suffix))
}

fn valid_suffix(suffix: &str) -> bool {
    let mut bytes = suffix.bytes();
    let mut fragment = false;
    while let Some(b) = bytes.next() {
        match b {
            b'#' if !fragment => fragment = true,
            b'%' => {
                if !(0..2).all(|_| bytes.next().is_some_and(|digit| digit.is_ascii_hexdigit())) {
                    return false;
                }
            }
            _ if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@/?".contains(&b) => {}
            _ => return false,
        }
    }
    true
}
