use super::super::*;

/// histexpand.c history_expand (with bash configuration: quotes inhibit
/// expansion, bash no-expand char set, comment char from histchars[2]).
pub fn history_expand(
    hstring: &str,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
) -> HistExpandResult {
    let mut modified = false;
    let mut only_printing = false;

    // Quick substitution: caret-x-caret-y equals double-bang :s with carets
    // (histexpand.c:952-961).
    if hstring.starts_with(ctx.chars.subst) {
        let string = format!("{}{}:s{}", ctx.chars.expand, ctx.chars.expand, hstring);
        let result = expand_pass(&string, hist, state, ctx, &mut modified, &mut only_printing);
        if result.status < 0 {
            return result;
        }
        if only_printing {
            return HistExpandResult {
                status: 2,
                text: result.text,
            };
        }
        return HistExpandResult {
            status: i32::from(modified),
            text: result.text,
        };
    }

    // Pass 1: find the first expansion candidate (histexpand.c:990-1079).
    let chars: Vec<char> = hstring.chars().collect();
    let len = chars.len();
    let mut dquote = false;
    let mut i = 0usize;
    let mut candidate: Option<usize> = None;
    while i < len {
        let c = chars[i];
        let cc = chars.get(i + 1).copied();
        if ctx.chars.comment != '\0'
            && c == ctx.chars.comment
            && !dquote
            && (i == 0 || member(chars[i - 1], HISTORY_WORD_DELIMITERS))
        {
            // The rest of the line is a comment: no expansion.
            break;
        } else if c == ctx.chars.expand {
            if cc.is_none_or(|ch| member(ch, NO_EXPAND_CHARS))
                || (dquote && cc == Some('"'))
                || bash_history_inhibit_expansion(&chars, i, ctx)
            {
                i += 1;
                continue;
            } else {
                candidate = Some(i);
                break;
            }
        } else if dquote && c == BS && cc == Some('"') {
            i += 1;
        } else if c == '"' {
            dquote = !dquote;
        } else if !dquote && c == '\'' {
            // Single quotes inhibit history expansion (outside double quotes;
            // histexpand.c:1052-1063).
            let flag = i > 0 && chars[i - 1] == '$';
            i += 1;
            i = hist_string_extract_single_quoted(hstring, i, u32::from(flag));
            if i >= len {
                break;
            }
        } else if c == BS && (cc == Some('\'') || cc == Some(ctx.chars.expand)) {
            i += 1;
        }
        i += 1;
    }

    if candidate.is_none() {
        return HistExpandResult {
            status: 0,
            text: hstring.to_string(),
        };
    }

    // Pass 2: perform the substitutions (histexpand.c:1105-1290).
    let result = expand_pass(hstring, hist, state, ctx, &mut modified, &mut only_printing);
    if result.status < 0 {
        return result;
    }
    if only_printing {
        return HistExpandResult {
            status: 2,
            text: result.text,
        };
    }
    HistExpandResult {
        status: i32::from(modified),
        text: result.text,
    }
}

/// The expansion pass (histexpand.c:1105-1290).
fn expand_pass(
    string: &str,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
    modified: &mut bool,
    only_printing: &mut bool,
) -> HistExpandResult {
    let chars: Vec<char> = string.chars().collect();
    let len = chars.len();
    let mut result = String::new();
    let mut i = 0usize;
    let mut dquote = false;
    let mut passc = false;

    while i < len {
        let tchar = chars[i];
        if passc {
            passc = false;
            result.push(tchar);
            i += 1;
            continue;
        }

        if tchar == ctx.chars.expand {
            let cc = chars.get(i + 1).copied();
            if cc.is_none_or(|ch| member(ch, NO_EXPAND_CHARS)) || (dquote && cc == Some('"')) {
                result.push(tchar);
                i += 1;
                continue;
            }
            // Inhibit check against the expansion-so-far (histexpand.c:1229):
            // append the expansion char and the following char, check, then
            // un-add the following char on inhibition.
            let save_len = result.chars().count();
            let mut probe = result.clone();
            probe.push(tchar);
            if let Some(ccc) = cc {
                probe.push(ccc);
            }
            let probe_chars: Vec<char> = probe.chars().collect();
            let inhibited = bash_history_inhibit_expansion(&probe_chars, save_len, ctx);
            if inhibited {
                result.push(tchar);
                i += 1;
                continue;
            }

            let qc = if dquote { Some('"') } else { None };
            let mut eindex = i;
            let mut temp: Option<String> = None;
            let current_line = result.clone();
            let r = history_expand_internal(
                string,
                i,
                qc,
                &mut eindex,
                &mut temp,
                &current_line,
                hist,
                state,
                ctx,
            );
            if r < 0 {
                return HistExpandResult {
                    status: -1,
                    text: temp.unwrap_or_else(|| "history expansion failed".to_string()),
                };
            }
            if let Some(temp) = temp {
                *modified = true;
                if !temp.is_empty() {
                    result.push_str(&temp);
                }
            }
            *only_printing |= r == 1;
            i = eindex;
            continue;
        }

        match tchar {
            BS => {
                passc = true;
                result.push(tchar);
            }
            '"' => {
                dquote = !dquote;
                result.push(tchar);
            }
            '\'' if !dquote => {
                // Single quotes inhibit history expansion: copy verbatim,
                // including the opening quote, through the closing quote
                // (histexpand.c:1171-1185).
                let flag = i > 0 && chars[i - 1] == '$';
                result.push(chars[i]);
                i += 1;
                let end = hist_string_extract_single_quoted(string, i, u32::from(flag));
                let upto = (end + 1).min(len);
                while i < upto {
                    result.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            c if ctx.chars.comment != '\0'
                && c == ctx.chars.comment
                && !dquote
                && (i == 0 || member(chars[i - 1], HISTORY_WORD_DELIMITERS)) =>
            {
                // The comment char at a word start: copy the rest verbatim
                // (histexpand.c:1196-1208).
                while i < len {
                    result.push(chars[i]);
                    i += 1;
                }
                break;
            }
            _ => result.push(tchar),
        }
        i += 1;
    }

    HistExpandResult {
        status: 0,
        text: result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SingleEntryHist;

    impl HistLookup for SingleEntryHist {
        fn base(&self) -> usize {
            1
        }
        fn length(&self) -> usize {
            1
        }
        fn get(&self, offset: usize) -> Option<&str> {
            (offset == 1).then_some("echo alpha beta")
        }
    }

    #[test]
    fn overflowing_event_and_word_specifiers_fail_without_panicking() {
        let ctx = HistCtx {
            chars: HistChars::default(),
            posix: false,
        };
        let mut state = HistEngineState::default();

        let ev = history_expand(
            "!999999999999999999999999",
            &SingleEntryHist,
            &mut state,
            ctx,
        );
        assert_eq!(ev.status, -1);
        assert!(ev.text.contains("event not found"), "text={}", ev.text);

        let ws = history_expand("!!:9223372036854775807", &SingleEntryHist, &mut state, ctx);
        assert_eq!(ws.status, -1);
        assert!(ws.text.contains("bad word specifier"), "text={}", ws.text);

        assert_eq!(history_arg_extract(0, i64::MAX, "echo a b", ctx), None);
        assert_eq!(history_arg_extract(i64::MIN, 0, "echo a b", ctx), None);
    }
}
