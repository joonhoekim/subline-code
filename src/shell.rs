//! Text for a POSIX shell.

/// One word of a command line. Plain words stay readable.
pub fn quote(word: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_./:=@%+,".contains(&b);
    if !word.is_empty() && word.bytes().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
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
        ] {
            let script = format!("printf %s {}", quote(word));
            let out = std::process::Command::new("sh")
                .args(["-c", &script])
                .output()
                .unwrap();
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                if word == "-n" { "-n" } else { word }
            );
        }
        assert_eq!(quote("src/main.rs"), "src/main.rs");
    }
}
