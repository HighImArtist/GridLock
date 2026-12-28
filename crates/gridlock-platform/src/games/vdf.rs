//! Valve's text KeyValues format (`.vdf`, `.acf`), as far as Steam's own
//! configuration files use it: quoted keys, quoted values, nested blocks.
//!
//! Reading builds a tree. Writing never re-serialises a file: [`set_value`]
//! replaces or inserts exactly one value in the original text and then
//! proves, by parsing the result, that nothing else changed.

/// One value: text, or a block of key/value pairs in file order.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Str(String),
    Obj(Vec<(String, Node)>),
}

impl Node {
    /// Follow `path` from this block. Key names compare without case, as
    /// Steam does; the first match wins.
    pub fn get(&self, path: &[&str]) -> Option<&Node> {
        let mut cur = self;
        for want in path {
            let Node::Obj(items) = cur else { return None };
            cur = &items.iter().find(|(k, _)| k.eq_ignore_ascii_case(want))?.1;
        }
        Some(cur)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::Str(s) => Some(s),
            Node::Obj(_) => None,
        }
    }

    pub fn entries(&self) -> &[(String, Node)] {
        match self {
            Node::Obj(v) => v,
            Node::Str(_) => &[],
        }
    }

    pub fn text(&self, path: &[&str]) -> Option<&str> {
        self.get(path)?.as_str()
    }

    /// The in-memory version of [`set_value`], used to check its result.
    fn set(&mut self, path: &[&str], value: &str) -> Result<(), String> {
        let Node::Obj(items) = self else { return Err("not a block".into()) };
        let (first, rest) = path.split_first().ok_or("empty path")?;
        let pos = items.iter().position(|(k, _)| k.eq_ignore_ascii_case(first));
        if rest.is_empty() {
            match pos {
                Some(i) => items[i].1 = Node::Str(value.to_string()),
                None => items.push((first.to_string(), Node::Str(value.to_string()))),
            }
            return Ok(());
        }
        match pos {
            Some(i) => items[i].1.set(rest, value),
            None if rest.len() == 1 => {
                items.push((first.to_string(), Node::Obj(vec![(rest[0].to_string(), Node::Str(value.to_string()))])));
                Ok(())
            }
            None => Err(format!("\"{first}\" is not in the file")),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Text,
    Open,
    Close,
}

struct Tok {
    kind: Kind,
    text: String,
    start: usize,
    end: usize,
}

/// Files larger than this are not Steam configuration.
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 64;

fn tokenize(s: &str) -> Result<Vec<Tok>, String> {
    if s.len() > MAX_BYTES {
        return Err("file is too large".into());
    }
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                out.push(Tok { kind: Kind::Open, text: String::new(), start: i, end: i + 1 });
                i += 1;
            }
            b'}' => {
                out.push(Tok { kind: Kind::Close, text: String::new(), start: i, end: i + 1 });
                i += 1;
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut text = Vec::new();
                loop {
                    match b.get(i) {
                        None => return Err("a quoted text never ends".into()),
                        Some(b'"') => break,
                        Some(b'\\') => {
                            match b.get(i + 1) {
                                Some(b'n') => text.push(b'\n'),
                                Some(b't') => text.push(b'\t'),
                                Some(b'\\') => text.push(b'\\'),
                                Some(b'"') => text.push(b'"'),
                                Some(other) => text.extend_from_slice(&[b'\\', *other]),
                                None => return Err("a quoted text never ends".into()),
                            }
                            i += 2;
                        }
                        Some(c) => {
                            text.push(*c);
                            i += 1;
                        }
                    }
                }
                i += 1;
                let text = String::from_utf8(text).map_err(|_| "text is not UTF-8".to_string())?;
                out.push(Tok { kind: Kind::Text, text, start, end: i });
            }
            _ => {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'{' | b'}' | b'"') {
                    i += 1;
                }
                out.push(Tok { kind: Kind::Text, text: s[start..i].to_string(), start, end: i });
            }
        }
    }
    Ok(out)
}

fn parse_block(toks: &[Tok], i: &mut usize, depth: usize, top: bool) -> Result<Node, String> {
    if depth > MAX_DEPTH {
        return Err("blocks are nested too deep".into());
    }
    let mut items = Vec::new();
    loop {
        let Some(t) = toks.get(*i) else {
            return if top { Ok(Node::Obj(items)) } else { Err("a block is never closed".into()) };
        };
        match t.kind {
            Kind::Close if top => return Err("a closing brace without a block".into()),
            Kind::Close => {
                *i += 1;
                return Ok(Node::Obj(items));
            }
            Kind::Open => return Err("a block without a name".into()),
            Kind::Text => {
                let key = t.text.clone();
                *i += 1;
                let Some(v) = toks.get(*i) else { return Err(format!("\"{key}\" has no value")) };
                match v.kind {
                    Kind::Text => {
                        items.push((key, Node::Str(v.text.clone())));
                        *i += 1;
                    }
                    Kind::Open => {
                        *i += 1;
                        items.push((key, parse_block(toks, i, depth + 1, false)?));
                    }
                    Kind::Close => return Err(format!("\"{key}\" has no value")),
                }
            }
        }
    }
}

pub fn parse(s: &str) -> Result<Node, String> {
    let toks = tokenize(s)?;
    parse_block(&toks, &mut 0, 0, true)
}

/// Where a path ends in the token list.
enum Found {
    /// The value exists: its span in the text (quotes included).
    Value(usize, usize),
    /// The search stopped inside a block that lacks the next key. `missing`
    /// path elements are left; `close` is where that block's `}` starts.
    Missing { missing: usize, close: usize },
}

fn skip_block(toks: &[Tok], i: &mut usize) {
    let mut depth = 1;
    while depth > 0 && *i < toks.len() {
        match toks[*i].kind {
            Kind::Open => depth += 1,
            Kind::Close => depth -= 1,
            Kind::Text => {}
        }
        *i += 1;
    }
}

/// Search one block body (after its `{`, or the whole file at the top).
fn find(toks: &[Tok], i: &mut usize, path: &[&str], top: bool, end: usize) -> Result<Found, String> {
    loop {
        let Some(t) = toks.get(*i) else {
            return if top { Ok(Found::Missing { missing: path.len(), close: end }) } else { Err("a block is never closed".into()) };
        };
        match t.kind {
            Kind::Close => return Ok(Found::Missing { missing: path.len(), close: t.start }),
            Kind::Open => return Err("a block without a name".into()),
            Kind::Text => {
                let hit = t.text.eq_ignore_ascii_case(path[0]);
                *i += 1;
                let Some(v) = toks.get(*i) else { return Err("a key has no value".into()) };
                match v.kind {
                    Kind::Text => {
                        if hit && path.len() == 1 {
                            return Ok(Found::Value(v.start, v.end));
                        }
                        *i += 1;
                    }
                    Kind::Open => {
                        *i += 1;
                        if hit && path.len() > 1 {
                            return find(toks, i, &path[1..], false, end);
                        }
                        skip_block(toks, i);
                    }
                    Kind::Close => return Err("a key has no value".into()),
                }
            }
        }
    }
}

fn quote(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Set the text value at `path`, changing nothing else in `text`.
///
/// Every block on the path must exist, except the last one (the block that
/// holds the value), which is created when missing. The result is parsed and
/// compared with the expected tree; any other difference is an error and no
/// text is returned.
pub fn set_value(text: &str, path: &[&str], value: &str) -> Result<String, String> {
    if path.is_empty() || path.iter().any(|p| p.is_empty() || p.chars().any(|c| c.is_control() || c == '"' || c == '\\')) {
        return Err("invalid path".into());
    }
    if value.chars().any(char::is_control) {
        return Err("the value contains a control character".into());
    }
    let before = parse(text)?;
    let toks = tokenize(text)?;
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let out = match find(&toks, &mut 0, path, true, text.len())? {
        Found::Value(start, end) => format!("{}{}{}", &text[..start], quote(value), &text[end..]),
        Found::Missing { missing, close } if missing <= 2 && close < text.len() => {
            // Insert before the block's closing brace, one level deeper
            // than the brace itself.
            let line = text[..close].rfind('\n').map_or(0, |n| n + 1);
            let lead = &text[line..close];
            let (at, indent, pre) = if lead.chars().all(|c| c == ' ' || c == '\t') { (line, lead, "") } else { (close, "", nl) };
            let key = path[path.len() - 1];
            let body = if missing == 1 {
                format!("{pre}{indent}\t{}\t\t{}{nl}", quote(key), quote(value))
            } else {
                let block = path[path.len() - 2];
                format!(
                    "{pre}{indent}\t{}{nl}{indent}\t{{{nl}{indent}\t\t{}\t\t{}{nl}{indent}\t}}{nl}",
                    quote(block),
                    quote(key),
                    quote(value)
                )
            };
            format!("{}{}{}", &text[..at], body, &text[at..])
        }
        Found::Missing { missing, .. } => {
            return Err(format!("\"{}\" is not in the file", path[path.len() - missing]));
        }
    };
    let mut want = before;
    want.set(path, value)?;
    if parse(&out)? != want {
        return Err("the edit would have changed more than one value; nothing was written".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real `localconfig.vdf`: several blocks named "apps",
    /// only one of them on the launch-options path.
    const LOCALCONFIG: &str = "\"UserLocalConfigStore\"\n{\n\t\"Broadcast\"\n\t{\n\t\t\"Permissions\"\t\t\"0\"\n\t}\n\t\"apps\"\n\t{\n\t\t\"730\"\n\t\t{\n\t\t\t\"LaunchOptions\"\t\t\"-wrong\"\n\t\t}\n\t}\n\t\"Software\"\n\t{\n\t\t\"Valve\"\n\t\t{\n\t\t\t\"Steam\"\n\t\t\t{\n\t\t\t\t\"apps\"\n\t\t\t\t{\n\t\t\t\t\t\"730\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1764950000\"\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"-novid \\\"quoted arg\\\" C:\\\\dir\"\n\t\t\t\t\t\t\"cloud\"\n\t\t\t\t\t\t{\n\t\t\t\t\t\t\t\"last_sync_state\"\t\t\"synchronized\"\n\t\t\t\t\t\t}\n\t\t\t\t\t}\n\t\t\t\t\t\"1091500\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LastPlayed\"\t\t\"1764000000\"\n\t\t\t\t\t}\n\t\t\t\t}\n\t\t\t\t\"LastPlayedTimesSyncTime\"\t\t\"1764950001\"\n\t\t\t}\n\t\t}\n\t}\n\t\"WebStorage\"\n\t{\n\t\t\"apps\"\t\t\"{\\\"730\\\":1}\"\n\t}\n}\n";

    const APPS: [&str; 5] = ["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"];

    fn path(app: &str) -> Vec<&str> {
        let mut p = APPS.to_vec();
        p.extend([app, "LaunchOptions"]);
        p
    }

    #[test]
    fn reads_escapes_and_the_right_apps_block() {
        let t = parse(LOCALCONFIG).unwrap();
        assert_eq!(t.text(&path("730")), Some("-novid \"quoted arg\" C:\\dir"));
        // Key names compare without case.
        assert_eq!(
            t.text(&["userlocalconfigstore", "software", "valve", "steam", "Apps", "730", "launchoptions"]),
            Some("-novid \"quoted arg\" C:\\dir")
        );
        assert_eq!(t.text(&path("1091500")), None);
        assert_eq!(t.text(&["UserLocalConfigStore", "WebStorage", "apps"]), Some("{\"730\":1}"));
    }

    #[test]
    fn replaces_only_that_value() {
        let new = set_value(LOCALCONFIG, &path("730"), "gamemoderun %command% -novid \"a b\"").unwrap();
        assert_eq!(parse(&new).unwrap().text(&path("730")), Some("gamemoderun %command% -novid \"a b\""));
        // One line differs, the rest is byte-identical.
        let (a, b): (Vec<_>, Vec<_>) = (LOCALCONFIG.lines().collect(), new.lines().collect());
        assert_eq!(a.len(), b.len());
        assert_eq!(a.iter().zip(&b).filter(|(x, y)| x != y).count(), 1);
        assert!(new.contains("\t\t\t\t\t\t\"LaunchOptions\"\t\t\"gamemoderun %command% -novid \\\"a b\\\"\"\n"));
        // The decoy block outside the path is untouched.
        assert!(new.contains("\"LaunchOptions\"\t\t\"-wrong\""));
    }

    #[test]
    fn inserts_the_key_and_the_app_block_when_missing() {
        let new = set_value(LOCALCONFIG, &path("1091500"), "mangohud %command%").unwrap();
        assert!(
            new.contains(
                "\t\t\t\t\t\t\"LastPlayed\"\t\t\"1764000000\"\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"mangohud %command%\"\n\t\t\t\t\t}\n"
            ),
            "{new}"
        );
        assert_eq!(new.len(), LOCALCONFIG.len() + "\t\t\t\t\t\t\"LaunchOptions\"\t\t\"mangohud %command%\"\n".len());

        let new = set_value(LOCALCONFIG, &path("42"), "x").unwrap();
        let t = parse(&new).unwrap();
        assert_eq!(t.text(&path("42")), Some("x"));
        assert_eq!(t.text(&path("730")), Some("-novid \"quoted arg\" C:\\dir"));
        assert!(new.contains("\t\t\t\t\t\"42\"\n\t\t\t\t\t{\n\t\t\t\t\t\t\"LaunchOptions\"\t\t\"x\"\n\t\t\t\t\t}\n\t\t\t\t}\n"), "{new}");
        // The new block went into the right "apps", not the decoy.
        assert_eq!(t.get(&["UserLocalConfigStore", "apps"]).unwrap().entries().len(), 1);
    }

    #[test]
    fn refuses_what_it_cannot_do_safely() {
        // A missing parent further up is never invented.
        let e = set_value("\"UserLocalConfigStore\"\n{\n}\n", &path("730"), "x").unwrap_err();
        assert!(e.contains("Software"), "{e}");
        assert!(set_value(LOCALCONFIG, &path("730"), "a\nb").is_err());
        assert!(set_value("\"a\" { \"b\" ", &["a", "b"], "x").is_err());
        assert!(set_value(LOCALCONFIG, &[], "x").is_err());
        assert!(parse("\"a\" \"b\" }").is_err());
        assert!(parse("\"a\" { { } }").is_err());
    }

    #[test]
    fn unquoted_tokens_comments_and_one_line_blocks() {
        let t = parse("// header\nAppState { appid 730 // c\n name \"Counter-Strike 2\" }").unwrap();
        assert_eq!(t.text(&["AppState", "appid"]), Some("730"));
        assert_eq!(t.text(&["appstate", "name"]), Some("Counter-Strike 2"));
        // The brace shares its line with content: still a valid insert.
        let new = set_value("\"a\" { \"b\" \"1\" }", &["a", "c"], "2").unwrap();
        assert_eq!(parse(&new).unwrap().text(&["a", "c"]), Some("2"));
        assert_eq!(parse(&new).unwrap().text(&["a", "b"]), Some("1"));
    }

    #[test]
    fn windows_line_endings_are_kept() {
        let src = "\"a\"\r\n{\r\n\t\"b\"\t\t\"1\"\r\n}\r\n";
        let new = set_value(src, &["a", "c"], "2").unwrap();
        assert_eq!(new, "\"a\"\r\n{\r\n\t\"b\"\t\t\"1\"\r\n\t\"c\"\t\t\"2\"\r\n}\r\n");
    }
}
