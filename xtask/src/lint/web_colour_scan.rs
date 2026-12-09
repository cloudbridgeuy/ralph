use super::web_colour::is_ident_char;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lang {
    Css,
    Js,
    Markup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slash {
    Regex,
    Division,
    Ambiguous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    Quote(char),
    Template,
    RawRest,
}

const RESERVED_BEFORE_REGEX: &[&str] = &[
    "return",
    "typeof",
    "case",
    "void",
    "in",
    "delete",
    "new",
    "throw",
    "instanceof",
    "else",
    "do",
];

const CONTEXTUAL_NAMES: &[&str] = &["of", "yield", "await", "let"];

fn is_js_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

fn starts_url(out: &str, rest: &str) -> bool {
    rest.get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("url("))
        && out.chars().next_back().is_none_or(|c| !is_ident_char(c))
}

fn word_reading(code: &str) -> Slash {
    let start = code
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_js_word_char(*c))
        .last()
        .map_or(code.len(), |(at, _)| at);
    let word = &code[start..];
    if code[..start].ends_with('.') {
        Slash::Division
    } else if RESERVED_BEFORE_REGEX.contains(&word) {
        Slash::Regex
    } else if CONTEXTUAL_NAMES.contains(&word) {
        Slash::Ambiguous
    } else {
        Slash::Division
    }
}

fn slash_reading(before: &str) -> Slash {
    let code = before.trim_end();
    let Some(last) = code.chars().next_back() else {
        return Slash::Regex;
    };
    if code.ends_with("++") || code.ends_with("--") {
        return Slash::Division;
    }
    match last {
        ')' | '}' => Slash::Ambiguous,
        ']' | '"' | '\'' | '`' => Slash::Division,
        c if "(,=:[!&|?{;>+-*%<~^".contains(c) => Slash::Regex,
        c if is_js_word_char(c) => word_reading(code),
        _ => Slash::Ambiguous,
    }
}

fn regex_len(rest: &str) -> usize {
    let mut in_class = false;
    let mut escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        if c == '\n' {
            return at;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => return at + 1,
            _ => {}
        }
    }
    rest.len()
}

fn embedded_region(rest: &str) -> Option<(usize, usize, Lang)> {
    let (name, lang) = [("script", Lang::Js), ("style", Lang::Css)]
        .into_iter()
        .find(|(name, _)| {
            rest.get(1..=name.len())
                .is_some_and(|tag| rest.starts_with('<') && tag.eq_ignore_ascii_case(name))
                && rest[1 + name.len()..]
                    .starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace())
        })?;
    let open = rest.find('>')? + 1;
    let body = &rest[open..];
    let len = body
        .to_ascii_lowercase()
        .find(&format!("</{name}"))
        .unwrap_or(body.len());
    Some((open, len, lang))
}

fn line_len(rest: &str) -> usize {
    rest.find('\n').unwrap_or(rest.len())
}

struct Lexer<'a> {
    text: &'a str,
    lang: Lang,
    at: usize,
    out: String,
    mode: Mode,
    interpolations: Vec<usize>,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn copy(&mut self, len: usize) {
        self.out.push_str(&self.text[self.at..self.at + len]);
        self.at += len;
    }

    fn copy_escape(&mut self) {
        let rest = self.rest();
        let escaped = rest[1..].chars().next().map_or(0, char::len_utf8);
        self.copy(1 + escaped);
    }

    fn run(mut self) -> String {
        while let Some(c) = self.rest().chars().next() {
            match self.mode {
                Mode::RawRest => self.copy(self.rest().len()),
                Mode::Quote(open) => self.quote(c, open),
                Mode::Template => self.template(c),
                Mode::Code => self.code(c),
            }
        }
        self.out
    }

    fn quote(&mut self, c: char, open: char) {
        if c == '\\' {
            return self.copy_escape();
        }
        if c == open || c == '\n' {
            self.mode = Mode::Code;
        }
        self.copy(c.len_utf8());
    }

    fn template(&mut self, c: char) {
        if c == '\\' {
            return self.copy_escape();
        }
        if self.rest().starts_with("${") {
            self.interpolations.push(0);
            self.mode = Mode::Code;
            return self.copy(2);
        }
        if c == '`' {
            self.mode = Mode::Code;
        }
        self.copy(c.len_utf8());
    }

    fn code(&mut self, c: char) {
        let rest = self.rest();
        let js = self.lang == Lang::Js;
        let markup = self.lang == Lang::Markup;
        if c == '\\' {
            self.copy_escape();
        } else if let Some((open, len, lang)) = embedded_region(rest).filter(|_| markup) {
            self.copy(open);
            self.out
                .push_str(&strip_comments(&rest[open..open + len], lang));
            self.at += len;
        } else if let Some(body) = rest.strip_prefix("/*").filter(|_| !markup) {
            let end = body.find("*/").map_or(rest.len(), |found| found + 4);
            self.out.push(' ');
            self.out.extend(rest[..end].chars().filter(|c| *c == '\n'));
            self.at += end;
        } else if js && rest.starts_with("//") {
            self.out.push(' ');
            self.at += line_len(rest);
        } else if js && c == '/' {
            self.slash();
        } else if !js && starts_url(&self.out, rest) {
            self.url();
        } else {
            self.open(c);
            self.copy(c.len_utf8());
        }
    }

    fn open(&mut self, c: char) {
        match (self.lang, c) {
            (Lang::Markup, _) => {}
            (_, '"' | '\'') => self.mode = Mode::Quote(c),
            (Lang::Js, '`') => self.mode = Mode::Template,
            (Lang::Js, '{') => {
                if let Some(depth) = self.interpolations.last_mut() {
                    *depth += 1;
                }
            }
            (Lang::Js, '}') => match self.interpolations.last_mut() {
                Some(0) => {
                    self.interpolations.pop();
                    self.mode = Mode::Template;
                }
                Some(depth) => *depth -= 1,
                None => {}
            },
            _ => {}
        }
    }

    fn slash(&mut self) {
        match slash_reading(&self.out) {
            Slash::Regex => self.copy(regex_len(self.rest())),
            Slash::Division => self.copy(1),
            Slash::Ambiguous => self.raw_line(),
        }
    }

    fn raw_line(&mut self) {
        let line = &self.rest()[..line_len(self.rest())];
        let state_unknown = line.contains('`')
            || line.contains("/*")
            || line.ends_with('\\')
            || (!self.interpolations.is_empty() && line.contains(['{', '}']));
        self.copy(line.len());
        if state_unknown {
            self.mode = Mode::RawRest;
        }
    }

    fn url(&mut self) {
        match url_end(&self.rest()[4..]) {
            Some(len) => self.at += 4 + len,
            None => self.copy(line_len(self.rest())),
        }
    }
}

pub(super) fn strip_comments(text: &str, lang: Lang) -> String {
    Lexer {
        text,
        lang,
        at: 0,
        out: String::with_capacity(text.len()),
        mode: Mode::Code,
        interpolations: Vec::new(),
    }
    .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Terminator {
    Semicolon,
    OpenBrace,
    CloseBrace,
    End,
}

pub(super) struct Statement<'a> {
    pub(super) line: usize,
    pub(super) text: &'a str,
    pub(super) terminator: Terminator,
}

pub(super) fn statement_between(
    text: &str,
    start: usize,
    end: usize,
    terminator: Terminator,
) -> Option<Statement<'_>> {
    let piece = &text[start..end];
    let body = piece.trim_start();
    if body.trim().is_empty() {
        return None;
    }
    let lead = &piece[..piece.len() - body.len()];
    Some(Statement {
        line: 1 + text[..start].matches('\n').count() + lead.matches('\n').count(),
        text: body.trim_end(),
        terminator,
    })
}

pub(super) fn statements(text: &str) -> Vec<Statement<'_>> {
    let mut found = Vec::new();
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (_, '\\') => escaped = true,
            (Some(_), '\n') => quote = None,
            (Some(open), c) if c == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, ';' | '{' | '}') => {
                let terminator = match c {
                    ';' => Terminator::Semicolon,
                    '{' => Terminator::OpenBrace,
                    _ => Terminator::CloseBrace,
                };
                found.extend(statement_between(text, start, at, terminator));
                start = at + 1;
            }
            (None, _) => {}
        }
    }
    found.extend(statement_between(text, start, text.len(), Terminator::End));
    found
}

fn closing_quote(body: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (at, c) in body.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if c == quote => return Some(at),
            _ => {}
        }
    }
    None
}

fn url_end(rest: &str) -> Option<usize> {
    let line = &rest[..line_len(rest)];
    let body = line.trim_start();
    let skipped = line.len() - body.len();
    let search_from = match body.chars().next().filter(|c| *c == '"' || *c == '\'') {
        Some(quote) => skipped + closing_quote(body, quote)? + 1,
        None => 0,
    };
    line[search_from..].find(')').map(|at| search_from + at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statement_parts(text: &str) -> Vec<(usize, &str, Terminator)> {
        statements(text)
            .into_iter()
            .map(|s| (s.line, s.text, s.terminator))
            .collect()
    }

    #[test]
    fn statements_split_at_semicolons_and_braces() {
        assert_eq!(
            statement_parts("a {\n  color:\n    red;\n  margin: 0\n}\nb"),
            vec![
                (1, "a", Terminator::OpenBrace),
                (2, "color:\n    red", Terminator::Semicolon),
                (4, "margin: 0", Terminator::CloseBrace),
                (6, "b", Terminator::End),
            ]
        );
    }

    #[test]
    fn statements_skip_blank_pieces_and_quoted_separators() {
        assert_eq!(statement_parts(" ; } \n"), vec![]);
        assert_eq!(
            statement_parts("a::after { content: \"{;}\"; }"),
            vec![
                (1, "a::after", Terminator::OpenBrace),
                (1, "content: \"{;}\"", Terminator::Semicolon),
            ]
        );
    }

    #[test]
    fn the_url_call_is_dropped() {
        assert_eq!(strip_comments("a url(x.svg) b", Lang::Css), "a  b");
        assert_eq!(strip_comments("a url(\"x)y.png\") b", Lang::Css), "a  b");
        assert_eq!(strip_comments("URL(#add)", Lang::Css), "");
        assert_eq!(strip_comments("curl(red) b", Lang::Css), "curl(red) b");
        assert_eq!(strip_comments("none", Lang::Css), "none");
    }

    #[test]
    fn block_comments_are_blanked_and_keep_their_newlines() {
        assert_eq!(
            strip_comments("a/* x\ny */b", Lang::Css),
            "a b".replace(' ', " \n")
        );
        assert_eq!(strip_comments("a /* x */ b\nc", Lang::Css), "a   b\nc");
        assert_eq!(strip_comments("a /* open\nstill", Lang::Css), "a  \n");
    }

    #[test]
    fn line_comments_are_stripped_only_when_asked() {
        assert_eq!(strip_comments("a // x\nb", Lang::Js), "a  \nb");
        assert_eq!(strip_comments("a // x\nb", Lang::Css), "a // x\nb");
    }

    #[test]
    fn comment_openers_inside_strings_are_text() {
        assert_eq!(
            strip_comments("u = \"http://x\"; v", Lang::Js),
            "u = \"http://x\"; v"
        );
        assert_eq!(strip_comments("u = '/* y'; v", Lang::Js), "u = '/* y'; v");
        assert_eq!(
            strip_comments("u = `//${a}`; v", Lang::Js),
            "u = `//${a}`; v"
        );
        assert_eq!(
            strip_comments("u = \"a\\\"//b\"; v", Lang::Js),
            "u = \"a\\\"//b\"; v"
        );
    }

    #[test]
    fn an_unclosed_string_ends_at_the_line() {
        assert_eq!(strip_comments("don't\n// x", Lang::Js), "don't\n ");
    }

    #[test]
    fn the_contents_of_url_are_dropped_whole_in_css_only() {
        assert_eq!(strip_comments("url(http://x/*y)", Lang::Css), "");
        assert_eq!(strip_comments("url(\"//x\") b", Lang::Css), " b");
        assert_eq!(
            strip_comments("u = URL(\"#fff\"); // c", Lang::Js),
            "u = URL(\"#fff\");  "
        );
    }

    #[test]
    fn a_backslash_escapes_the_next_character_outside_strings_too() {
        assert_eq!(
            strip_comments(".a\\\" { content: \"/*\"; color: #fff }", Lang::Css),
            ".a\\\" { content: \"/*\"; color: #fff }"
        );
        assert_eq!(strip_comments("a\\/* b */c", Lang::Css), "a\\/* b */c");
    }

    #[test]
    fn a_quoted_url_skips_escaped_quotes() {
        assert_eq!(
            strip_comments("url(\"a\\\")/*\"); color: #fff;", Lang::Css),
            "; color: #fff;"
        );
        assert_eq!(strip_comments("url('a\\'b') c", Lang::Css), " c");
    }

    #[test]
    fn an_unclosed_url_keeps_the_rest_of_its_line_raw() {
        assert_eq!(
            strip_comments("a: url(a/*\n color:#fff; */", Lang::Css),
            "a: url(a/*\n color:#fff; */"
        );
    }

    #[test]
    fn statements_skip_escaped_quotes() {
        assert_eq!(
            statement_parts(".x { content: \"\\\"{\"; color: #fff }"),
            vec![
                (1, ".x", Terminator::OpenBrace),
                (1, "content: \"\\\"{\"", Terminator::Semicolon),
                (1, "color: #fff", Terminator::CloseBrace),
            ]
        );
    }

    #[test]
    fn markup_lexes_script_as_js_and_style_as_css() {
        assert_eq!(
            strip_comments("<p>a/*b</p>\n<i>c*/</i>", Lang::Markup),
            "<p>a/*b</p>\n<i>c*/</i>"
        );
        assert_eq!(
            strip_comments("<script>x = /[/*]/; // c\n</script>", Lang::Markup),
            "<script>x = /[/*]/;  \n</script>"
        );
        assert_eq!(
            strip_comments("<STYLE media=\"x\">a /* c */ b</Style>/* d", Lang::Markup),
            "<STYLE media=\"x\">a   b</Style>/* d"
        );
        assert_eq!(
            strip_comments("<p>\"<script>URL(a) // c</script>", Lang::Markup),
            "<p>\"<script>URL(a)  </script>"
        );
        assert_eq!(
            strip_comments("<scripts>/* c */<script src=x></script>", Lang::Markup),
            "<scripts>/* c */<script src=x></script>"
        );
    }

    #[test]
    fn a_url_after_unicode_whitespace_does_not_panic() {
        assert_eq!(strip_comments("url(\u{3000}x.svg) b", Lang::Css), " b");
        assert_eq!(strip_comments("url(\u{3000}\"x.svg\") b", Lang::Css), " b");
        assert_eq!(
            strip_comments("url(\u{3000}\"x", Lang::Css),
            "url(\u{3000}\"x"
        );
        assert_eq!(
            strip_comments("url(\u{3000}\"x", Lang::Css),
            "url(\u{3000}\"x"
        );
    }

    #[test]
    fn an_unclosed_quote_ends_the_statement_quote_at_the_newline() {
        assert_eq!(
            statement_parts("a { x: \"q;\nb: c; }"),
            vec![
                (1, "a", Terminator::OpenBrace),
                (1, "x: \"q;\nb: c", Terminator::Semicolon),
            ]
        );
    }

    #[test]
    fn a_regex_literal_is_kept_whole() {
        for text in [
            "x = /\\/\\//; y",
            "x = /[/*]/g; y",
            "f(/a\\/b/, 1); y",
            "  /[//]/.test(s); y",
            "a ? /x/ : /y/; y",
        ] {
            assert_eq!(strip_comments(text, Lang::Js), text);
        }
    }

    #[test]
    fn a_slash_after_a_value_is_division_and_a_comment_still_strips() {
        assert_eq!(strip_comments("x = a / b; // c", Lang::Js), "x = a / b;  ");
        assert_eq!(
            strip_comments("x = a[0] / 2; // c", Lang::Js),
            "x = a[0] / 2;  "
        );
        assert_eq!(
            strip_comments("x = i++ / 2; // c", Lang::Js),
            "x = i++ / 2;  "
        );
        assert_eq!(strip_comments("/\\//; // c", Lang::Css), "/\\//; // c");
    }

    #[test]
    fn the_rest_of_the_line_after_an_ambiguous_slash_is_kept_raw() {
        for text in [
            "x = f(a) / 2; // c\ny",
            "if (ok) /[//]/.test(s); // c\ny",
            "x = of / 2; // c\ny",
            "} /a/; // c\ny",
        ] {
            assert_eq!(strip_comments(text, Lang::Js), text, "{text}");
        }
        assert_eq!(
            strip_comments("x = f(a) / 2;\n// c", Lang::Js),
            "x = f(a) / 2;\n "
        );
    }

    #[test]
    fn an_ambiguous_slash_whose_line_may_open_a_template_or_comment_keeps_the_file_raw() {
        for text in [
            "x = f(a) / `${b}\n// c\n`; y",
            "x = f(a) / 2; /* c\n*/ y",
            "x = `${f(a) / {}}`\n// c",
            "x = f(a) / \\\n// c",
        ] {
            assert_eq!(strip_comments(text, Lang::Js), text, "{text}");
        }
    }

    #[test]
    fn a_template_nests_through_its_interpolations() {
        assert_eq!(
            strip_comments("x = `${\"`\"}` + \"//\"; // c", Lang::Js),
            "x = `${\"`\"}` + \"//\";  "
        );
        assert_eq!(
            strip_comments("x = `a${`b${c}//`}//`; // c", Lang::Js),
            "x = `a${`b${c}//`}//`;  "
        );
        assert_eq!(
            strip_comments("x = `${ {a: 1}.a }//`; // c", Lang::Js),
            "x = `${ {a: 1}.a }//`;  "
        );
    }

    #[test]
    fn a_regex_literal_is_only_special_in_scripts() {
        assert_eq!(strip_comments("x = /*c*/ 1", Lang::Js), "x =   1");
        assert_eq!(strip_comments("x = /a/*c*/", Lang::Css), "x = /a ");
    }

    #[test]
    fn a_regex_literal_after_an_operator_or_keyword_is_kept_whole() {
        for text in [
            "f = s => /\\/\\//.test(s); y",
            "return /\\/\\//.test(s); y",
            "x = a < /\\/\\//; y",
            "x = typeof /\\/\\//; y",
            "case /\\/\\//: y",
            "  else /\\/\\//.test(s); y",
            "x = 1 - /\\/\\//.x; y",
        ] {
            assert_eq!(strip_comments(text, Lang::Js), text, "{text}");
        }
    }

    #[test]
    fn a_slash_after_a_name_ending_in_a_keyword_is_division() {
        assert_eq!(
            strip_comments("x = myreturn / 2; // c", Lang::Js),
            "x = myreturn / 2;  "
        );
        assert_eq!(
            strip_comments("x = a.of / 2; // c", Lang::Js),
            "x = a.of / 2;  "
        );
    }
}
