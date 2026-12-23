//! Addresses that are told from where another is, as RFC 3986 has them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The whole address that `reference` is for a file at `base`.
pub(crate) fn join(base: &str, reference: &str) -> String {
    let reference = reference.split('#').next().unwrap_or_default();
    if has_scheme(reference) {
        return reference.into();
    }
    let base = base.split('#').next().unwrap_or_default();
    let (scheme, rest) = match base.split_once(':') {
        Some((scheme, rest)) if has_scheme(base) => (scheme, rest),
        _ => ("", base),
    };
    let mut out = String::from(scheme);
    if !scheme.is_empty() {
        out.push(':');
    }
    if reference.starts_with("//") {
        out.push_str(reference);
        return out;
    }
    let (host, path) = match rest.strip_prefix("//") {
        Some(after) => rest.split_at(2 + after.find(['/', '?']).unwrap_or(after.len())),
        None => ("", rest),
    };
    out.push_str(host);
    let (path, query) = cut_query(path);
    if reference.is_empty() || reference.starts_with('?') {
        out.push_str(path);
        out.push_str(if reference.is_empty() {
            query
        } else {
            reference
        });
        return out;
    }
    let (new, query) = cut_query(reference);
    let folder = if new.starts_with('/') {
        ""
    } else {
        path.rfind('/').map_or("", |at| &path[..=at])
    };
    let is_whole = new.starts_with('/') || folder.starts_with('/') || !host.is_empty();
    push_path(&mut out, &format!("{folder}{new}"), is_whole);
    out.push_str(query);
    out
}

/// Whether it starts with a name such as `https:`.
fn has_scheme(address: &str) -> bool {
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte);
    address.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|first: char| first.is_ascii_alphabetic()) && scheme.bytes().all(is_name)
    })
}

/// The path, and the query with its mark.
fn cut_query(address: &str) -> (&str, &str) {
    address.split_at(address.find('?').unwrap_or(address.len()))
}

/// Adds `path`, with `.` and `..` followed.
fn push_path(out: &mut String, path: &str, is_whole: bool) {
    let mut names: Vec<&str> = Vec::new();
    let mut last = "";
    for name in path.strip_prefix('/').unwrap_or(path).split('/') {
        last = name;
        match name {
            "." => {}
            ".." => {
                names.pop();
            }
            name => names.push(name),
        }
    }
    // a folder ends with a slash
    if matches!(last, "." | "..") {
        names.push("");
    }
    if is_whole {
        out.push('/');
    }
    out.push_str(&names.join("/"));
}

#[cfg(test)]
mod tests {
    use super::join;

    #[test]
    fn it_follows_the_examples_of_the_standard() {
        let cases = [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("g..", "http://a/b/c/g.."),
            ("./g/.", "http://a/b/c/g/"),
            ("g/../h", "http://a/b/c/h"),
            ("g?y/./x", "http://a/b/c/g?y/./x"),
        ];
        for (reference, whole) in cases {
            assert_eq!(join("http://a/b/c/d;p?q", reference), whole, "{reference}");
        }
        assert_eq!(join("video/main.m3u8", "a.ts"), "video/a.ts");
        assert_eq!(join("https://a.b", "c.ts"), "https://a.b/c.ts");
    }
}
