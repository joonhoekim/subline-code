use anyhow::{Context, Result, ensure};
use url::{Host, Url};

/// Check the full link before storing it or handing it to a desktop opener.
pub fn validate_preview(url: &str) -> Result<&str> {
    ensure!(
        url.len() <= 2048 && url.is_ascii(),
        "preview URL must be at most 2048 visible ASCII characters"
    );
    let (_, authority, suffix) = parse_http(url)?;
    ensure!(
        valid_suffix(suffix),
        "invalid preview path, query or fragment"
    );
    Ok(authority)
}

/// Match the browser's origin serialization. Never persist a live tab's route.
pub fn tab_origin(url: &str) -> Result<String> {
    browser_origin(url, false)
}

/// A local-only preference applies to the top-level document at each action.
pub fn browser_origin(url: &str, local_only: bool) -> Result<String> {
    let (parsed, _, _) = parse_http(url)?;
    if local_only {
        ensure!(
            matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")),
            "local-only browser mode requires localhost, 127.0.0.1 or [::1]"
        );
    }
    let origin = parsed.origin().ascii_serialization();
    ensure!(origin.len() <= 2048, "invalid tab origin");
    Ok(origin)
}

fn parse_http(input: &str) -> Result<(Url, &str, &str)> {
    // The browser parser repairs some malformed URLs. Require an explicit
    // authority and reject credentials before any such normalization.
    ensure!(
        input.len() <= 32768
            && !input.contains('\\')
            && !input.chars().any(|c| c.is_control() || c.is_whitespace()),
        "expected a URL up to 32768 bytes without spaces, controls or backslashes"
    );
    let (scheme, rest) = input
        .split_once("://")
        .context("expected an HTTP or HTTPS URL")?;
    ensure!(
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"),
        "expected an HTTP or HTTPS URL"
    );
    let (authority, suffix) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "expected a host without credentials"
    );
    let parsed = Url::parse(input).context("invalid browser URL")?;
    ensure!(
        !authority.ends_with(':') && parsed.port() != Some(0),
        "invalid browser port"
    );
    let host = if authority.ends_with(']') {
        authority
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host)
    };
    match parsed.host().context("missing browser host")? {
        Host::Ipv4(ip) => ensure!(ip.to_string() == host, "expected dotted decimal IPv4"),
        Host::Domain(name) => ensure!(
            name.strip_suffix('.')
                .unwrap_or(name)
                .split('.')
                .all(|label| !label.is_empty()),
            "invalid browser hostname"
        ),
        Host::Ipv6(_) => {}
    }
    Ok((parsed, authority, suffix))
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
