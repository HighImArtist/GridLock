//! Steam launch options as a list of words: add or remove one wrapper
//! (`gamemoderun`) or one environment setting (`NAME=value`) and leave every
//! other word exactly as the user wrote it.
//!
//! Anything that looks like a shell script (`;`, `|`, `&`, `$(`, redirection,
//! a quoted `%command%`) is refused: GridLock does not guess what it means.

/// One thing GridLock can put in front of `%command%`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// A program that starts the game, like `gamemoderun`.
    Wrapper(&'static str),
    /// An environment setting, name and value.
    Env(&'static str, &'static str),
}

const COMMAND: &str = "%command%";

/// Split on whitespace outside quotes. Words keep their quotes and escapes.
fn split(s: &str) -> Vec<String> {
    split_checked(s).0
}

/// The words, and whether a quote was still open at the end.
fn split_checked(s: &str) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            (None, '"' | '\'') => {
                quote = Some(c);
                cur.push(c);
            }
            (Some(q), c) if c == q => {
                quote = None;
                cur.push(c);
            }
            (q, '\\') if q != Some('\'') => {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (_, c) => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    (out, quote.is_some())
}

/// Why these launch options can't be edited word by word, if they can't.
pub fn refusal(s: &str) -> Option<&'static str> {
    if s.len() > 2000 {
        return Some("the launch options are too long to edit safely");
    }
    if s.chars().any(|c| c.is_control()) {
        return Some("the launch options contain a control character");
    }
    if s.chars().any(|c| matches!(c, ';' | '|' | '&' | '`' | '<' | '>')) || s.contains("$(") {
        return Some("the launch options are a shell script");
    }
    let (words, open_quote) = split_checked(s);
    if open_quote {
        return Some("a quote is never closed");
    }
    let exact = words.iter().filter(|w| *w == COMMAND).count();
    if s.matches(COMMAND).count() != exact || exact > 1 {
        return Some("%command% is quoted or used more than once");
    }
    None
}

fn env_name(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let ok =
        !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then_some(name)
}

/// Whether `word` is in effect: before `%command%`, with this exact value.
pub fn has(s: &str, word: Word) -> bool {
    let words = split(s);
    let Some(cmd) = words.iter().position(|w| w == COMMAND) else { return false };
    words[..cmd].iter().any(|w| match word {
        Word::Wrapper(name) => w == name,
        Word::Env(k, v) => w.strip_prefix(k).and_then(|r| r.strip_prefix('=')) == Some(v),
    })
}

/// The launch options with `word` switched on or off.
pub fn set(s: &str, word: Word, on: bool) -> Result<String, String> {
    if let Some(why) = refusal(s) {
        return Err(why.into());
    }
    let mut words = split(s);
    let mut cmd = match words.iter().position(|w| w == COMMAND) {
        Some(i) => i,
        None if !on => return Ok(s.trim().to_string()),
        // Without %command% the whole text is arguments for the game.
        None => {
            words.insert(0, COMMAND.to_string());
            0
        }
    };
    // Remove what is there (any value of the same setting).
    let mut i = 0;
    while i < cmd {
        let same = match word {
            Word::Wrapper(name) => words[i] == name,
            Word::Env(k, _) => env_name(&words[i]) == Some(k),
        };
        if same {
            words.remove(i);
            cmd -= 1;
        } else {
            i += 1;
        }
    }
    if on {
        match word {
            // Settings go first, wrappers directly in front of the game.
            Word::Env(k, v) => words.insert(0, format!("{k}={v}")),
            Word::Wrapper(name) => words.insert(cmd, name.to_string()),
        }
    }
    Ok(if words.len() == 1 && words[0] == COMMAND { String::new() } else { words.join(" ") })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GM: Word = Word::Wrapper("gamemoderun");
    const HUD: Word = Word::Wrapper("mangohud");
    const SM: Word = Word::Env("NVPRESENT_ENABLE_SMOOTH_MOTION", "1");

    #[test]
    fn on_and_off_from_empty() {
        let a = set("", GM, true).unwrap();
        assert_eq!(a, "gamemoderun %command%");
        assert!(has(&a, GM) && !has(&a, HUD));
        let b = set(&a, SM, true).unwrap();
        assert_eq!(b, "NVPRESENT_ENABLE_SMOOTH_MOTION=1 gamemoderun %command%");
        let c = set(&b, HUD, true).unwrap();
        assert_eq!(c, "NVPRESENT_ENABLE_SMOOTH_MOTION=1 gamemoderun mangohud %command%");
        let d = set(&c, GM, false).unwrap();
        assert_eq!(d, "NVPRESENT_ENABLE_SMOOTH_MOTION=1 mangohud %command%");
        let e = set(&set(&d, SM, false).unwrap(), HUD, false).unwrap();
        assert_eq!(e, "", "nothing of ours left means no launch options");
    }

    #[test]
    fn keeps_the_users_own_words() {
        // Plain arguments become arguments after %command%.
        assert_eq!(set("-novid -high", GM, true).unwrap(), "gamemoderun %command% -novid -high");
        // What was there stays in place and in order.
        let s = "WINEDLLOVERRIDES=\"dinput8=n,b\" gamescope -f -W 1920 -- %command% -dx12 --name \"a b\"";
        let on = set(s, GM, true).unwrap();
        assert_eq!(on, "WINEDLLOVERRIDES=\"dinput8=n,b\" gamescope -f -W 1920 -- gamemoderun %command% -dx12 --name \"a b\"");
        assert_eq!(set(&on, GM, false).unwrap(), s);
        // Switching off something that is not there changes nothing.
        assert_eq!(set(s, HUD, false).unwrap(), s);
        assert_eq!(set("-novid", HUD, false).unwrap(), "-novid");
        // Already on: unchanged.
        assert_eq!(set(&on, GM, true).unwrap(), on);
    }

    #[test]
    fn a_setting_with_another_value_is_replaced_not_doubled() {
        let s = "NVPRESENT_ENABLE_SMOOTH_MOTION=0 %command%";
        assert!(!has(s, SM));
        assert_eq!(set(s, SM, true).unwrap(), "NVPRESENT_ENABLE_SMOOTH_MOTION=1 %command%");
        // A word after %command% belongs to the game, not to us.
        let s = "%command% gamemoderun NVPRESENT_ENABLE_SMOOTH_MOTION=1";
        assert!(!has(s, GM) && !has(s, SM));
        assert_eq!(set(s, GM, false).unwrap(), s);
        // A longer name that starts the same is a different setting.
        let s = "NVPRESENT_ENABLE_SMOOTH_MOTION_X=1 %command%";
        assert!(!has(s, SM));
        assert_eq!(set(s, SM, true).unwrap(), "NVPRESENT_ENABLE_SMOOTH_MOTION=1 NVPRESENT_ENABLE_SMOOTH_MOTION_X=1 %command%");
    }

    #[test]
    fn scripts_are_refused() {
        for s in [
            "echo hi; %command%",
            "%command% | tee log",
            "true && %command%",
            "FOO=$(date) %command%",
            "`x` %command%",
            "bash -c \"%command%\"",
            "%command% %command%",
            "%command% > out.txt",
            "a\nb",
            "-name \"never closed %command%",
        ] {
            assert!(refusal(s).is_some(), "{s}");
            assert!(set(s, GM, true).is_err(), "{s}");
        }
        assert!(refusal("PROTON_LOG=1 %command% -w 1920 'a b' \"c d\"").is_none());
        assert!(refusal("").is_none());
        assert!(refusal("--title \"it's\" %command%").is_none());
    }
}
