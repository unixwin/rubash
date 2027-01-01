//! Tilde expansion helpers for compound array assignment elements.

use super::*;

impl Executor {
    /// GNU subst.c:4357 expand_string_assignment (reached with
    /// W_ASSIGNMENT from subst.c:11432): each unquoted element value of a
    /// compound assignment undergoes the assignment tilde pass (leading
    /// `~` and `~` after `:`). Quoted elements stay literal, and tilde
    /// text introduced by parameter expansion is never re-expanded because
    /// this pass sees the raw element text (array.tests: aa=([0]=~/a:~/b)
    /// stores the expanded paths while bb=([0]="~/a:~/b") stays literal).
    pub(in crate::executor) fn expand_tilde_in_compound_assignment(
        &self,
        name: &str,
        value: &str,
    ) -> String {
        let Some(inner) = value
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
        else {
            return value.to_string();
        };

        // GNU arrayfunc.c:630 assign_assoc_from_kvlist: an associative
        // kv-pair KEY expands through expand_subscript_string (leading `~`
        // only — `:`-tilde needs the W_ASSIGNMENT internal_tilde flag that
        // subst.c:11063 deliberately leaves unset), while the VALUE expands
        // through expand_assignment_string_to_string (`:`-tilde armed). An
        // indexed bare element goes through expand_words_no_vars
        // (arrayfunc.c:610) which has no `:`-tilde either. Only `[k]=v`
        // element values and odd-position assoc kvlist values take `:`-tilde.
        let base = name.strip_suffix('+').unwrap_or(name);
        let base = base.split('[').next().unwrap_or(base);
        let assoc = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base);
        let tokens: Vec<String> = split_compound_element_words(inner);
        // kvpair_assignment_p (arrayfunc.c:665): a list is kv-pair form when
        // its first element does not open a `[subscript]=` element.
        let kvlist = tokens.first().is_some_and(|token| !token.starts_with('['));
        let mut elements: Vec<String> = Vec::new();
        for (index, token) in tokens.iter().enumerate() {
            let expand_after_colon = token.starts_with('[') || (assoc && kvlist && index % 2 == 1);
            elements.push(self.expand_compound_element_tilde(token, expand_after_colon));
        }
        format!("({})", elements.join(" "))
    }

    fn expand_compound_element_tilde(&self, token: &str, expand_after_colon: bool) -> String {
        const DQ_DATA: &str = crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
        // rubash#391: the `[k]=` split must mirror read_token_word's
        // element arm (parse.y:5635-5651) — the subscript ends at the
        // quote-aware matched `]` (parse_matched_pair P_ARRAYSUB: a quoted
        // or escaped `]` is data), and only an `=` directly after that
        // closer makes the element `[sub]=value`. The old plain
        // `find("]=")` split INSIDE a quoted span (`[ "a]=b" ]` became
        // subscript ` "a` + value `b" ]` and the element was lost). The
        // hoisted quote sentinels (E307/E302) count as quotes in the walk.
        let (prefix, element) = if token.starts_with('[') {
            let chars: Vec<char> = token.chars().collect();
            let dq: char = crate::executor::markers::ASSIGN_DATA_DQUOTE;
            let sq: char = crate::executor::markers::ASSIGN_HOISTED_SQUOTE;
            let shadow: Vec<char> = chars
                .iter()
                .map(|c| match c {
                    c if *c == sq => '\'',
                    c if *c == dq => '"',
                    other => *other,
                })
                .collect();
            match crate::lexer::arraysub_span_len(&shadow) {
                Some(end) if shadow.get(end) == Some(&'=') => {
                    let key: String = self.expand_compound_tilde_segment(
                        &chars[1..end - 1].iter().collect::<String>(),
                    );
                    let value: String = chars[end + 1..].iter().collect();
                    (format!("[{key}]="), value)
                }
                _ => (String::new(), token.to_string()),
            }
        } else {
            (String::new(), token.to_string())
        };
        let element = element.as_str();
        // E307 is the hoisted single-quote sentinel (SQ_DATA) — a hoisted
        // quoted element is literal like a `'`/`"`-quoted one.
        if element.starts_with('\'')
            || element.starts_with('"')
            || element.starts_with(DQ_DATA)
            || element.starts_with(ASSIGN_HOISTED_SQUOTE)
        {
            return token.to_string();
        }
        if !tilde_expand::assignment_value_needs_tilde_expansion(element, expand_after_colon) {
            return token.to_string();
        }
        // GNU subst.c:4357 expand_string_assignment: each `:`-separated
        // segment expands a leading `~`/`~word`; the `/rest` tail keeps
        // source status so `$x`/`$( )` there still expand later. The
        // expanded tilde text is DATA — GNU backslash-quotes expanded
        // subscript text for the same reason (sh_backslash_quote,
        // subst.c:11147): escape it so re-tokenization keeps `\`,
        // whitespace and metacharacters verbatim without suppressing the
        // tail's later expansions.
        let mut output = String::new();
        if expand_after_colon {
            let mut start = 0;
            for (index, ch) in element.char_indices() {
                if index == 0 || ch != ':' {
                    continue;
                }
                output.push_str(&self.expand_compound_tilde_segment(&element[start..index]));
                output.push(':');
                start = index + ch.len_utf8();
            }
            output.push_str(&self.expand_compound_tilde_segment(&element[start..]));
        } else {
            // expand_subscript_string / expand_words_no_vars semantics: only
            // a leading `~` expands; `:`-tilde is not armed.
            output.push_str(&self.expand_compound_tilde_segment(element));
        }
        format!("{prefix}{output}")
    }

    fn expand_compound_tilde_segment(&self, segment: &str) -> String {
        if !segment.starts_with('~') {
            return segment.to_string();
        }
        // GNU lib/tilde/tilde.c: the tilde word is `~`/`~word` up to `/`.
        let word_end = segment[1..]
            .find('/')
            .map(|i| i + 1)
            .unwrap_or(segment.len());
        let (tilde_word, rest) = segment.split_at(word_end);
        let expanded = tilde_expand::expand_tilde_segment(tilde_word, &self.shell_state.env_vars);
        let mut protected = String::with_capacity(expanded.len() * 2 + rest.len());
        for ch in expanded.chars() {
            if !(ch.is_ascii_alphanumeric()
                || matches!(ch, '_' | '/' | '.' | ':' | ',' | '%' | '@' | '+' | '-'))
            {
                protected.push('\\');
            }
            protected.push(ch);
        }
        protected.push_str(rest);
        protected
    }
}
