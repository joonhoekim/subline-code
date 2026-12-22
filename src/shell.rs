//! Text for a shell: sh, bash, zsh and fish.

/// One word of a command line. Plain words stay readable. Backslashes stand
/// outside the quotes, because fish reads them as escapes inside. zsh looks up
/// a word that starts with `=` as a command.
pub fn quote(word: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b);
    if !word.is_empty() && !word.starts_with('=') && word.bytes().all(plain) {
        word.to_owned()
    } else {
        let mut quoted = String::from("'");
        for c in word.chars() {
            if matches!(c, '\'' | '\\') {
                quoted.extend(["'\\", c.encode_utf8(&mut [0; 4]), "'"]);
            } else {
                quoted.push(c);
            }
        }
        quoted + "'"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_reads_back_every_word() {
        for word in [
            "plain/path-1",
            "",
            "a b",
            "it's",
            "$(rm) `x` \\",
            "한글",
            "a\nb",
            "~",
            "-n",
            "=ls",
            "end\\",
            r"a\'; echo pwned; #'",
            r"\\'\\\''",
        ] {
            for shell in ["sh", "bash", "zsh", "fish"] {
                let script = format!("printf %s {}", quote(word));
                let command = std::process::Command::new(shell)
                    .args(["-c", &script])
                    .output();
                // Only sh is on every machine.
                let out = match command {
                    Err(e) if shell != "sh" && e.kind() == std::io::ErrorKind::NotFound => continue,
                    out => out.unwrap(),
                };
                let read = String::from_utf8(out.stdout).unwrap();
                assert_eq!(read, word, "{shell}");
            }
        }
        // The rule for fish, also where it is not installed.
        assert_eq!(quote(r"a\'b"), r"'a'\\''\''b'");
        assert_eq!(quote("src/main.rs"), "src/main.rs");
    }
}
