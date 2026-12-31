//! The one glob matcher ([`glob_matches`]), and a list of globs asked of one path
//! ([`any_glob_matches`]). Pure, and compiled in the `core` lane.

/// Whether some glob of `globs` matches `path` ([`glob_matches`]); an empty list matches nothing.
pub fn any_glob_matches(globs: &[String], path: &str) -> bool {
    globs.iter().any(|glob| glob_matches(glob, path))
}

/// Match a glob `pattern` against a repo-relative `path` (spec 12, unit 3). `**` matches any
/// run of characters INCLUDING `/` (any number of path segments, and a trailing `/` is
/// optional so `a/**/b` also matches `a/b`); `*` matches any run EXCLUDING `/` (one path
/// segment); `?` matches a single non-`/` character; every other character is literal. Built
/// by translating the glob to an anchored regex; a malformed translation matches nothing.
pub fn glob_matches(pattern: &str, path: &str) -> bool {
    let mut re = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    re.push_str(".*");
                    // Swallow the separator after `**` so `a/**/b` matches `a/b` (zero dirs).
                    if chars.peek() == Some(&'/') {
                        chars.next();
                    }
                } else {
                    re.push_str("[^/]*");
                }
            }
            '?' => re.push_str("[^/]"),
            '.' | '+' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$' | '\\' => {
                re.push('\\');
                re.push(c);
            }
            _ => re.push(c),
        }
    }
    re.push('$');
    regex::Regex::new(&re)
        .map(|r| r.is_match(path))
        .unwrap_or(false)
}
