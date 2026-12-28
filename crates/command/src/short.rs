//! The short forms of the operator's commands (D262): a fixed table, and
//! not any unique beginning of a word, so that a new command never
//! changes what an old short form means.
//!
//! [`words`] puts the full words in their place before anything looks at
//! a command by its name: what DIAGNOSE X'008' may not give, what a load
//! script may not, the commands themselves and `ferritectl do`.

/// The short commands, each with the words it stands for.
///
/// None for the commands that end or disturb a system (`quit`, `reset`,
/// `load`, `stop` and the like) or are rare; `q` is CP's QUERY for who
/// forgets the `/`.
pub const COMMANDS: [(&str, &[&str]); 17] = [
    ("d", &["display"]),
    ("a", &["alter"]),
    ("c", &["compare"]),
    ("s", &["start"]),
    ("h", &["help"]),
    ("da", &["display", "storage", "absolute"]),
    ("dr", &["display", "storage", "real"]),
    ("dv", &["display", "storage", "virtual"]),
    ("dk", &["display", "key"]),
    ("dp", &["display", "psw"]),
    ("dg", &["display", "gpr"]),
    ("dc", &["display", "cr"]),
    ("df", &["display", "fpr"]),
    ("aa", &["alter", "storage", "absolute"]),
    ("ar", &["alter", "storage", "real"]),
    ("av", &["alter", "storage", "virtual"]),
    ("ak", &["alter", "key"]),
];

/// What `display` and `alter` show or change.
const WHAT: [(&str, &str); 1] = [("s", "storage")];
/// The kind of address after `display storage` and `alter storage`.
const SPACE: [(&str, &str); 3] = [("a", "absolute"), ("r", "real"), ("v", "virtual")];
/// The kind of reference of `compare`.
const REFERENCE: [(&str, &str); 3] = [("i", "instruction"), ("s", "store"), ("f", "fetch")];
/// The kind of address of `compare`, after the address.
const COMPARED: [(&str, &str); 3] = [("a", "absolute"), ("r", "real"), ("l", "logical")];

/// The words that the short command `word` stands for, in any case.
fn command(word: &str) -> Option<&'static [&'static str]> {
    COMMANDS
        .iter()
        .find(|(short, _)| short.eq_ignore_ascii_case(word))
        .map(|(_, long)| *long)
}

/// Whether `word` is a short command, in any case.
pub fn is_command(word: &str) -> bool {
    command(word).is_some()
}

/// Puts the full operand in the place `at`, where a short one of `table`
/// stands there.
fn operand(words: &mut [&str], at: usize, table: &[(&str, &'static str)]) {
    if let Some(word) = words.get_mut(at)
        && let Some((_, long)) = table.iter().find(|(s, _)| s.eq_ignore_ascii_case(word))
    {
        *word = long;
    }
}

/// The words of the command line `line`, short forms replaced by the full
/// words, the others as typed. Only a word's place says whether it is a
/// short operand, as `a`, `c` and `f` are hexadecimal digits too: the
/// address of `display storage a a` is X'A'. A line that begins with `/`
/// is the console's text and has no short forms.
pub fn words(line: &str) -> Vec<&str> {
    let mut words: Vec<&str> = line.split_whitespace().collect();
    let Some(first) = words.first().copied() else {
        return words;
    };
    if let Some(long) = command(first) {
        words.splice(..1, long.iter().copied());
    }
    let is = |word: &str, full: &str| word.eq_ignore_ascii_case(full);
    if is(words[0], "display") || is(words[0], "alter") {
        operand(&mut words, 1, &WHAT);
        if words.get(1).is_some_and(|w| is(w, "storage")) {
            operand(&mut words, 2, &SPACE);
        }
    } else if is(words[0], "compare") {
        operand(&mut words, 1, &REFERENCE);
        operand(&mut words, 3, &COMPARED);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each line and what it stands for.
    #[test]
    fn a_line_in_full_words() {
        for (short, long) in [
            ("d psw", "display psw"),
            ("D S R 412ac.20", "display storage real 412ac.20"),
            ("dr 412ac.20", "display storage real 412ac.20"),
            ("dv 201f0.8 cpu 1", "display storage virtual 201f0.8 cpu 1"),
            ("ar 54B200 4040", "alter storage real 54B200 4040"),
            ("a s v 0 00", "alter storage virtual 0 00"),
            ("dk 800", "display key 800"),
            ("ak a f8", "alter key a f8"),
            ("dg cpu 1", "display gpr cpu 1"),
            ("c i 201f08", "compare instruction 201f08"),
            ("c s 100 r stop all", "compare store 100 real stop all"),
            (
                "compare fetch 100 L trace",
                "compare fetch 100 logical trace",
            ),
            ("c", "compare"),
            ("s 1", "start 1"),
            ("h", "help"),
            // Hexadecimal digits in the place of an address or a value.
            ("da a", "display storage absolute a"),
            ("display storage a a", "display storage absolute a"),
            ("compare f 1000", "compare fetch 1000"),
            ("compare i f", "compare instruction f"),
            ("compare i a a", "compare instruction a absolute"),
            ("aa a aa", "alter storage absolute a aa"),
            ("start a", "start a"),
            ("alter gpr a 0000000A", "alter gpr a 0000000A"),
            // Not in its place, not a command's operand, or the console's.
            ("display key a", "display key a"),
            ("display gpr s", "display gpr s"),
            ("compare off a", "compare off a"),
            ("script s", "script s"),
            ("/d a,l", "/d a,l"),
            ("/ s", "/ s"),
            ("sh d s", "sh d s"),
            ("", ""),
        ] {
            assert_eq!(words(short).join(" "), long, "{short:?}");
        }
    }

    /// No short form stands for two things.
    #[test]
    fn each_short_form_is_there_once() {
        for (n, (short, _)) in COMMANDS.iter().enumerate() {
            assert!(
                COMMANDS[n + 1..].iter().all(|(other, _)| other != short),
                "{short}"
            );
        }
    }
}
