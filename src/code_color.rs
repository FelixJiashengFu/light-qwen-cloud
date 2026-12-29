//! Small shared lexer for presentation only. All spans borrow the original
//! text. Neither renderer evaluates code or uses a language tag as markup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Plain,
    Word,
    Literal,
    Number,
    Comment,
    Function,
    Type,
}

fn quoted(s: &[u8]) -> usize {
    let mut j = 1;
    while j < s.len() {
        if s[j] == s[0] {
            return j + 1;
        }
        if s[j] == b'\\' {
            j += 1;
        }
        j += 1;
    }
    s.len()
}

fn word(w: &str, next: Option<u8>) -> Ink {
    match w {
        "as" | "async" | "await" | "break" | "case" | "catch" | "class" | "const" | "continue"
        | "def" | "defer" | "do" | "elif" | "else" | "enum" | "except" | "export" | "extern"
        | "false" | "False" | "final" | "finally" | "fn" | "for" | "from" | "func" | "function"
        | "if" | "impl" | "import" | "in" | "interface" | "is" | "let" | "loop" | "match"
        | "mod" | "mut" | "new" | "None" | "not" | "null" | "or" | "and" | "pass" | "pub"
        | "raise" | "ref" | "return" | "self" | "static" | "struct" | "switch" | "this"
        | "throw" | "trait" | "true" | "True" | "try" | "type" | "use" | "var" | "while"
        | "with" | "yield" | "then" | "fi" | "done" | "end" => Ink::Word,
        "int" | "float" | "double" | "bool" | "string" | "str" | "void" | "char" | "f64"
        | "f32" | "i32" | "u32" | "usize" | "number" => Ink::Type,
        _ if matches!(next, Some(b'(' | b'!')) => Ink::Function,
        _ if w.as_bytes()[0].is_ascii_uppercase() => Ink::Type,
        _ => Ink::Plain,
    }
}

/// Fall back to one plain span when the input or styling cost is excessive.
pub fn spans<'a>(lang: &str, s: &'a str) -> Vec<(Ink, &'a str)> {
    let plain = || vec![(Ink::Plain, s)];
    if s.len() > 96 * 1024 || lang.len() > 40 {
        return plain();
    }
    let lowered = lang.to_ascii_lowercase();
    if matches!(lowered.as_str(), "diff" | "patch") {
        let mut out = Vec::new();
        for chunk in s.split_inclusive('\n') {
            let ink = if chunk.starts_with("+++")
                || chunk.starts_with("---")
                || chunk.starts_with("@@")
            {
                Ink::Word
            } else if chunk.starts_with('+') {
                Ink::Literal
            } else if chunk.starts_with('-') {
                Ink::Number
            } else {
                Ink::Plain
            };
            out.push((ink, chunk));
            if out.len() > 4096 {
                return plain();
            }
        }
        return if out.is_empty() { plain() } else { out };
    }
    let (hash, slash, dash) = match lowered.as_str() {
        "rs" | "rust" | "js" | "jsx" | "javascript" | "ts" | "tsx" | "typescript" | "java"
        | "c" | "cpp" | "c++" | "cs" | "c#" | "go" | "swift" | "kotlin" | "jsonc" | "css"
        | "scss" | "zig" | "typst" => (false, true, false),
        "py" | "python" | "sh" | "zsh" | "bash" | "shell" | "ps1" | "powershell" | "ruby" | "r"
        | "toml" | "yaml" | "yml" | "dockerfile" | "makefile" | "make" | "nix" | "md"
        | "markdown" => (true, false, false),
        "sql" | "lua" => (false, false, true),
        "html" | "xml" | "svg" | "tex" | "latex" | "json" => (false, false, false),
        _ => return plain(),
    };
    let b = s.as_bytes();
    let mut spans = Vec::new();
    let (mut i, mut start) = (0, 0);
    while i < b.len() {
        let ch = b[i];
        let (ink, end) = if (hash && ch == b'#')
            || (slash && b[i..].starts_with(b"//"))
            || (dash && b[i..].starts_with(b"--"))
            || (matches!(lowered.as_str(), "tex" | "latex") && ch == b'%')
        {
            (
                Ink::Comment,
                s[i..].find('\n').map_or(b.len(), |offset| i + offset),
            )
        } else if slash && b[i..].starts_with(b"/*") {
            (
                Ink::Comment,
                s[i + 2..]
                    .find("*/")
                    .map_or(b.len(), |offset| i + 4 + offset),
            )
        } else if matches!(lowered.as_str(), "html" | "xml" | "svg") && b[i..].starts_with(b"<!--")
        {
            (
                Ink::Comment,
                s[i + 4..]
                    .find("-->")
                    .map_or(b.len(), |offset| i + 7 + offset),
            )
        } else if matches!(ch, b'"' | b'\'' | b'`') {
            (Ink::Literal, i + quoted(&b[i..]))
        } else if ch.is_ascii_digit() {
            let mut j = i + 1;
            while j < b.len()
                && (b[j].is_ascii_alphanumeric()
                    || matches!(b[j], b'_' | b'.')
                    || (matches!(b[j], b'+' | b'-') && matches!(b[j - 1], b'E' | b'e')))
            {
                j += 1
            }
            (Ink::Number, j)
        } else if ch.is_ascii_alphabetic() || ch == b'_' {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1
            }
            (word(&s[i..j], b.get(j).copied()), j)
        } else {
            i += 1;
            continue;
        };
        if ink != Ink::Plain {
            if start < i {
                spans.push((Ink::Plain, &s[start..i]));
            }
            spans.push((ink, &s[i..end]));
            if spans.len() > 4096 {
                return plain();
            }
            start = end;
        }
        i = end;
    }
    if start < s.len() {
        spans.push((Ink::Plain, &s[start..]));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_text_exactly_including_unicode_and_unfinished_strings() {
        for (language, s) in [
            ("rust", "fn check() {\n  let a = 1.2e-6; // 中文\n}"),
            ("python", "print('测试 # 42') # 你好\n值=2"),
            ("js", "const t = `<i>汉字</i>`; /* blocks */"),
            ("json", "{\"水\": \"incomplete\\"),
            ("sh", "echo \"hello\""),
            ("sql", "SELECT * FROM users -- 备注\nWHERE id = 1;"),
            ("html", "<!-- comment --><div>hi</div>"),
            ("diff", "--- a\n+++ b\n@@ -1 +1 @@\n-old\n+new\n"),
            ("css", "body { color: #333; /* style */ }"),
            ("lua", "local x = 1 -- lua"),
            ("typst", "let f(x) = x + 1 // typst"),
            ("text", "plain `{}`"),
        ] {
            let result = spans(language, s);
            assert_eq!(result.iter().map(|(_, t)| *t).collect::<String>(), s);
        }
        assert!(spans("py", "x='foo#bar' # yes").contains(&(Ink::Comment, "# yes")));
        assert!(spans("sql", "SELECT 1 -- hi").contains(&(Ink::Comment, "-- hi")));
        assert!(spans("diff", "-old\n+new\n").contains(&(Ink::Literal, "+new\n")));
        assert_eq!(spans("rs", &"fn test ".repeat(8000)).len(), 1);
    }
}
