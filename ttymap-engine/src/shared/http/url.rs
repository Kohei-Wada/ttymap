//! URL helpers shared by HTTP callers.

/// Percent-encode a query-string value.
/// Unreserved chars (`A-Za-z0-9-_.~`) pass through, space becomes `+`,
/// everything else is `%HH` encoded.
pub fn urlencoded(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push_str(&format!("{:02X}", b));
            }
        }
    }
    out
}

/// An http(s) URL as reqwest's WHATWG parser sent it: tabs and
/// newlines dropped, the fragment cut, `\` read as `/` and dot
/// segments resolved in the path, and non-ASCII bytes, controls and
/// the WHATWG path / query sets percent-encoded. An existing `%XX` and
/// the delimiters are kept as they are. Other schemes pass unchanged.
pub(crate) fn normalize(url: &str) -> String {
    let cleaned: String = url
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let url = cleaned.split('#').next().unwrap_or_default();
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return url.to_string();
    }
    let (authority, rest) = rest.split_at(rest.find(['/', '\\', '?']).unwrap_or(rest.len()));
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let mut out = format!("{scheme}://{authority}");
    let path = remove_dot_segments(&path.replace('\\', "/"));
    encode_into(&mut out, &path, b" \"#<>?^`{}");
    if let Some(query) = query {
        out.push('?');
        encode_into(&mut out, query, b" \"#<>'");
    }
    out
}

/// Resolve a redirect's `Location` against the normalized `base`.
pub(crate) fn resolve(base: &str, location: &str) -> String {
    let location = location.trim();
    let scheme_len = location.find(':').filter(|&i| {
        let s = &location[..i];
        s.starts_with(|c: char| c.is_ascii_alphabetic())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if scheme_len.is_some() {
        return normalize(location);
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return normalize(location);
    };
    if let Some(rest) = location.strip_prefix("//") {
        return normalize(&format!("{scheme}://{rest}"));
    }
    let authority_end = scheme.len() + 3 + rest.find(['/', '?']).unwrap_or(rest.len());
    let (origin, path_query) = base.split_at(authority_end);
    let path = path_query.split('?').next().unwrap_or_default();
    let joined = if location.starts_with('/') {
        location.to_string()
    } else if location.starts_with('?') {
        format!("{path}{location}")
    } else if location.is_empty() || location.starts_with('#') {
        path_query.to_string()
    } else {
        let dir = path.rfind('/').map_or("/", |i| &path[..=i]);
        format!("{dir}{location}")
    };
    normalize(&format!("{origin}{joined}"))
}

fn remove_dot_segments(path: &str) -> String {
    let segments: Vec<&str> = path.strip_prefix('/').unwrap_or(path).split('/').collect();
    let mut out: Vec<&str> = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        let last = i + 1 == segments.len();
        match *segment {
            "." => {}
            ".." => {
                out.pop();
            }
            s => {
                out.push(s);
                continue;
            }
        }
        if last {
            out.push("");
        }
    }
    format!("/{}", out.join("/"))
}

fn encode_into(out: &mut String, s: &str, set: &[u8]) {
    for &b in s.as_bytes() {
        if !(0x20..0x7f).contains(&b) || set.contains(&b) {
            out.push_str(&format!("%{b:02X}"));
        } else {
            out.push(b as char);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_encodes_what_reqwest_did() {
        let cases = [
            ("http://h/w/東京", "http://h/w/%E6%9D%B1%E4%BA%AC"),
            ("http://h/s?q=a b", "http://h/s?q=a%20b"),
            ("http://h/s?q=a|b\"c<d>", "http://h/s?q=a|b%22c%3Cd%3E"),
            ("http://h/w/%E6%9D%B1", "http://h/w/%E6%9D%B1"),
            ("http://h/w/%zz%", "http://h/w/%zz%"),
            ("http://h/a b/c?x=1#frag", "http://h/a%20b/c?x=1"),
            (
                "http://h/p'^`{}x?q'^`{}y",
                "http://h/p'%5E%60%7B%7Dx?q%27^`{}y",
            ),
            ("http://h/p\tq", "http://h/pq"),
            ("http://h/a/../b/./c", "http://h/b/c"),
            ("http://h/a/b/..", "http://h/a/"),
            ("http://h/a\\b?q\\y", "http://h/a/b?q\\y"),
            ("http://h", "http://h/"),
            ("http://h?x=1", "http://h/?x=1"),
            (" https://h/x ", "https://h/x"),
            ("ftp://h/a b", "ftp://h/a b"),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize(input), expected, "{input:?}");
        }
    }

    #[test]
    fn resolve_location_forms() {
        let base = "https://h:8/a/b?q=1";
        let cases = [
            ("http://o/x y", "http://o/x%20y"),
            ("//o/x", "https://o/x"),
            ("/w/東京", "https://h:8/w/%E6%9D%B1%E4%BA%AC"),
            ("?r=2", "https://h:8/a/b?r=2"),
            ("c", "https://h:8/a/c"),
            ("../c", "https://h:8/c"),
            ("#f", "https://h:8/a/b?q=1"),
        ];
        for (location, expected) in cases {
            assert_eq!(resolve(base, location), expected, "{location:?}");
        }
    }
}
