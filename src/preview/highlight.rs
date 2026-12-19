//! A small, fast syntax highlighter for the preview pane. It is a lexer, not
//! a parser: it colours comments, strings, numbers, keywords, types and
//! markup tags for common languages, which is what makes a preview readable.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tok {
    Plain = 0,
    Keyword = 1,
    Str = 2,
    Comment = 3,
    Number = 4,
    Type = 5,
    Punct = 6,
    Tag = 7,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    CLike,
    Python,
    Shell,
    PowerShell,
    Sql,
    Markup,
    Json,
    Toml,
    Yaml,
    Markdown,
    Ini,
    Plain,
}

pub fn lang_for(ext: &str) -> Lang {
    match ext {
        "rs" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "cs" | "java" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "go" | "kt" | "kts" | "swift" | "dart" | "scala" | "php" | "slint"
        | "css" | "scss" | "less" | "zig" | "proto" | "gradle" | "glsl" | "hlsl" | "wgsl" | "m" | "mm" | "groovy" => Lang::CLike,
        "py" | "pyw" | "rb" | "r" | "pl" | "nim" | "ex" | "exs" | "cmake" | "dockerfile" | "makefile" | "gitignore" | "env" => Lang::Python,
        "sh" | "bash" | "zsh" | "bat" | "cmd" => Lang::Shell,
        "ps1" | "psm1" | "psd1" => Lang::PowerShell,
        "sql" | "lua" | "hs" => Lang::Sql,
        "html" | "htm" | "xml" | "xaml" | "svg" | "vue" | "svelte" | "csproj" | "vcxproj" | "props" | "targets" | "plist" | "resx" => Lang::Markup,
        "json" | "jsonc" | "ipynb" | "lock" => Lang::Json,
        "toml" => Lang::Toml,
        "yaml" | "yml" => Lang::Yaml,
        "md" | "markdown" => Lang::Markdown,
        "ini" | "cfg" | "conf" | "reg" | "inf" | "editorconfig" | "properties" => Lang::Ini,
        _ => Lang::Plain,
    }
}

fn keywords(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::CLike => &[
            "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "crate", "default", "defer", "delete", "do", "dyn", "else", "enum", "export", "extends", "extern",
            "false", "final", "finally", "fn", "for", "func", "function", "go", "if", "impl", "implements", "import", "in", "interface", "internal", "let", "loop", "match", "mod", "move",
            "mut", "namespace", "new", "nil", "null", "override", "package", "private", "protected", "pub", "public", "readonly", "ref", "return", "self", "Self", "static", "struct",
            "super", "switch", "this", "throw", "trait", "true", "try", "type", "typeof", "union", "unsafe", "use", "using", "var", "virtual", "void", "where", "while", "yield", "val",
            "when", "object", "fun", "property", "callback", "component", "inherits", "global", "out", "int", "float", "double", "char", "bool", "string", "auto", "unsigned", "long",
            "short", "sizeof", "template", "typename", "goto", "volatile", "register", "signed", "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize", "f32", "f64", "str",
        ],
        Lang::Python => &[
            "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is",
            "lambda", "None", "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield", "end", "begin", "module", "require", "self", "unless", "until", "do",
            "then", "nil", "puts", "FROM", "RUN", "CMD", "COPY", "WORKDIR", "ENV", "EXPOSE", "ENTRYPOINT", "ARG",
        ],
        Lang::Shell => &[
            "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac", "function", "in", "return", "export", "local", "echo", "set", "goto", "call", "exit", "rem", "REM",
            "echo", "SET", "IF", "ELSE", "FOR", "GOTO", "CALL", "EXIT",
        ],
        Lang::PowerShell => &[
            "begin", "break", "catch", "class", "continue", "data", "do", "dynamicparam", "else", "elseif", "end", "exit", "filter", "finally", "for", "foreach", "from", "function", "if", "in",
            "param", "process", "return", "switch", "throw", "trap", "try", "until", "using", "var", "while", "$true", "$false", "$null",
        ],
        Lang::Sql => &[
            "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create", "table", "drop", "alter", "index", "join", "left", "right", "inner", "outer", "on",
            "group", "by", "order", "having", "limit", "and", "or", "not", "null", "as", "primary", "key", "foreign", "references", "default", "distinct", "union", "case", "when", "then",
            "else", "end", "local", "function", "return", "if", "elseif", "nil", "true", "false", "for", "while", "do", "repeat", "until", "in", "is", "like", "exists", "integer", "text",
        ],
        Lang::Json | Lang::Yaml | Lang::Toml => &["true", "false", "null", "yes", "no", "on", "off"],
        _ => &[],
    }
}

fn line_comment(lang: Lang) -> &'static [&'static str] {
    match lang {
        Lang::CLike | Lang::Json => &["//"],
        Lang::Python | Lang::Toml | Lang::Yaml | Lang::PowerShell => &["#"],
        Lang::Shell => &["#", "::", "rem ", "REM "],
        Lang::Sql => &["--"],
        Lang::Ini => &[";", "#"],
        _ => &[],
    }
}

fn block_comment(lang: Lang) -> Option<(&'static str, &'static str)> {
    match lang {
        Lang::CLike | Lang::Json => Some(("/*", "*/")),
        Lang::Markup | Lang::Markdown => Some(("<!--", "-->")),
        Lang::PowerShell => Some(("<#", "#>")),
        Lang::Python => Some(("\"\"\"", "\"\"\"")),
        _ => None,
    }
}

/// Highlighter state carried between lines (open block comments).
#[derive(Default, Clone)]
pub struct State {
    in_block: bool,
}

fn push(tokens: &mut Vec<(Tok, String)>, kind: Tok, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = tokens.last_mut() {
        if last.0 == kind {
            last.1.push_str(text);
            return;
        }
    }
    tokens.push((kind, text.to_string()));
}

/// Tokenises one line. Tabs should already be expanded.
pub fn highlight_line(line: &str, lang: Lang, state: &mut State) -> Vec<(Tok, String)> {
    let mut tokens = Vec::new();
    if lang == Lang::Plain {
        push(&mut tokens, Tok::Plain, line);
        return tokens;
    }
    let chars: Vec<char> = line.chars().collect();
    let text: String = chars.iter().collect();
    let mut i = 0usize;
    let starts_with = |at: usize, pat: &str| -> bool {
        let p: Vec<char> = pat.chars().collect();
        at + p.len() <= chars.len() && chars[at..at + p.len()] == p[..]
    };
    let slice = |a: usize, b: usize| -> String { chars[a..b.min(chars.len())].iter().collect() };

    if lang == Lang::Markdown && !state.in_block {
        let t = text.trim_start();
        if t.starts_with('#') {
            push(&mut tokens, Tok::Tag, &text);
            return tokens;
        }
        if t.starts_with("```") || t.starts_with("> ") {
            push(&mut tokens, Tok::Comment, &text);
            return tokens;
        }
    }
    if lang == Lang::Ini || lang == Lang::Toml {
        let t = text.trim_start();
        if t.starts_with('[') && !state.in_block {
            push(&mut tokens, Tok::Tag, &text);
            return tokens;
        }
    }

    while i < chars.len() {
        // Inside a block comment.
        if state.in_block {
            let (_, close) = block_comment(lang).unwrap_or(("", "*/"));
            let start = i;
            while i < chars.len() && !starts_with(i, close) {
                i += 1;
            }
            if i < chars.len() {
                i += close.chars().count();
                state.in_block = false;
            }
            push(&mut tokens, Tok::Comment, &slice(start, i));
            continue;
        }
        let c = chars[i];
        // Block comment start.
        if let Some((open, _)) = block_comment(lang) {
            if starts_with(i, open) {
                state.in_block = true;
                let n = open.chars().count();
                push(&mut tokens, Tok::Comment, &slice(i, i + n));
                i += n;
                continue;
            }
        }
        // Line comment.
        if line_comment(lang).iter().any(|p| starts_with(i, p) && (*p != "#" || lang != Lang::Markdown)) {
            // Shell "::" and "rem" only count at line start.
            let at_start = chars[..i].iter().all(|c| c.is_whitespace());
            let p = line_comment(lang).iter().find(|p| starts_with(i, p)).copied().unwrap_or("");
            if !(matches!(p, "::" | "rem " | "REM ") && !at_start) {
                push(&mut tokens, Tok::Comment, &slice(i, chars.len()));
                break;
            }
        }
        // Markup tags.
        if lang == Lang::Markup && c == '<' {
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '>' {
                i += 1;
            }
            push(&mut tokens, Tok::Tag, &slice(start, i));
            continue;
        }
        if lang == Lang::Markup && (c == '>' || (c == '/' && i + 1 < chars.len() && chars[i + 1] == '>')) {
            let n = if c == '/' { 2 } else { 1 };
            push(&mut tokens, Tok::Tag, &slice(i, i + n));
            i += n;
            continue;
        }
        // Strings.
        if c == '"' || c == '\'' || (c == '`' && lang == Lang::CLike) {
            // Apostrophes inside words (don't, Rust lifetimes) are not strings.
            if c == '\'' && (lang == Lang::Markdown || lang == Lang::Markup || (i > 0 && chars[i - 1].is_alphanumeric()) || (lang == Lang::CLike && i + 2 < chars.len() && chars[i + 2] != '\'' && chars[i + 1] != '\\')) {
                push(&mut tokens, Tok::Plain, "'");
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            let s = slice(start, i);
            // JSON/YAML keys are shown as types.
            let rest: String = chars[i..].iter().collect();
            let kind = if matches!(lang, Lang::Json) && rest.trim_start().starts_with(':') { Tok::Type } else { Tok::Str };
            push(&mut tokens, kind, &s);
            continue;
        }
        // Numbers.
        if c.is_ascii_digit() && (i == 0 || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_') {
                i += 1;
            }
            push(&mut tokens, Tok::Number, &slice(start, i));
            continue;
        }
        // Identifiers and keywords.
        if c.is_alphabetic() || c == '_' || c == '$' || c == '@' {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '-' && lang == Lang::PowerShell) {
                i += 1;
            }
            let word = slice(start, i);
            let rest: String = chars[i..].iter().collect();
            let kind = if keywords(lang).iter().any(|k| k.eq_ignore_ascii_case(&word) && (lang == Lang::Sql || lang == Lang::PowerShell || *k == word)) {
                Tok::Keyword
            } else if matches!(lang, Lang::Yaml | Lang::Toml | Lang::Ini) && rest.trim_start().starts_with([':', '=']) && tokens.iter().all(|(k, t)| *k == Tok::Plain && t.trim().is_empty() || *k == Tok::Punct) {
                Tok::Type
            } else if lang == Lang::CLike && word.chars().next().is_some_and(|f| f.is_uppercase()) && word.chars().any(|c| c.is_lowercase()) {
                Tok::Type
            } else if word.starts_with('$') || word.starts_with('@') {
                Tok::Type
            } else {
                Tok::Plain
            };
            push(&mut tokens, kind, &word);
            continue;
        }
        if c.is_ascii_punctuation() {
            push(&mut tokens, Tok::Punct, &c.to_string());
        } else {
            push(&mut tokens, Tok::Plain, &c.to_string());
        }
        i += 1;
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(line: &str, lang: Lang) -> Vec<(Tok, String)> {
        highlight_line(line, lang, &mut State::default())
    }

    #[test]
    fn rust_line() {
        let t = kinds("let x = \"hi\"; // note", Lang::CLike);
        assert_eq!(t[0], (Tok::Keyword, "let".into()));
        assert!(t.contains(&(Tok::Str, "\"hi\"".into())));
        assert_eq!(t.last().unwrap(), &(Tok::Comment, "// note".into()));
    }

    #[test]
    fn block_comments_span_lines() {
        let mut s = State::default();
        let a = highlight_line("int a; /* start", Lang::CLike, &mut s);
        assert!(a.last().unwrap().0 == Tok::Comment);
        let b = highlight_line("still comment */ int b;", Lang::CLike, &mut s);
        assert_eq!(b[0], (Tok::Comment, "still comment */".into()));
        assert!(b.contains(&(Tok::Keyword, "int".into())));
    }

    #[test]
    fn json_keys_and_values() {
        let t = kinds(r#"  "name": "cairn", "n": 3, "ok": true"#, Lang::Json);
        assert!(t.contains(&(Tok::Type, "\"name\"".into())));
        assert!(t.contains(&(Tok::Str, "\"cairn\"".into())));
        assert!(t.contains(&(Tok::Number, "3".into())));
        assert!(t.contains(&(Tok::Keyword, "true".into())));
    }

    #[test]
    fn markdown_and_python() {
        assert_eq!(kinds("# Title", Lang::Markdown)[0].0, Tok::Tag);
        let t = kinds("def f(): # c", Lang::Python);
        assert_eq!(t[0], (Tok::Keyword, "def".into()));
        assert_eq!(t.last().unwrap().0, Tok::Comment);
    }

    #[test]
    fn apostrophes_in_prose_are_not_strings() {
        let t = kinds("don't stop", Lang::Markdown);
        assert!(t.iter().all(|(k, _)| *k != Tok::Str));
    }
}
