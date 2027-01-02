use super::*;

/// Result of BRACKMATCH (sm_loop.c:398-652): the C function returns a pattern
/// pointer — past `]` on match, 0 on no-match, `savep` (the entry pointer)
/// when the `[` should be treated as a literal.
enum Brack {
    /// Matched; pattern index just past the closing `]` (relative to the
    /// slice that started after the `[`).
    Match(usize),
    /// No match.
    NoMatch,
    /// Unterminated/`/`-interrupted class: the `[` is a literal character
    /// (C returns savep, which equals NOMATCH unless the tested character is
    /// itself `[`).
    LiteralOpen,
}

/// sm_loop.c:398-652 BRACKMATCH: `pat` starts just after the `[`. `test` is
/// the single name character being matched.
fn brackmatch(pat: &[char], test: char, flags: u32) -> Brack {
    let orig_test = test;
    let test = fold(test, flags);
    // Every "literal [`" exit in C checks `test == '['` (folded); `[` is
    // unaffected by folding.
    let lit = |_: usize| -> Brack {
        if test == '[' {
            Brack::LiteralOpen
        } else {
            Brack::NoMatch
        }
    };

    let mut p = 0usize;
    let not = matches!(pat.first(), Some('!') | Some('^'));
    if not {
        p += 1;
    }

    let mut c: char = pat.get(p).copied().unwrap_or('\0');
    p += 1;
    loop {
        let mut cstart = c;
        let mut cend = c;
        let mut isrange = false;

        // [=x=] POSIX.2 equivalence class (sm_loop.c:431-457).
        if c == '[' && pat.get(p) == Some(&'=') {
            if let Some(close) = parse_subbracket(&pat[p..], flags) {
                p += 1;
                // COLLSYM(p, close - p): name ends at the terminator.
                let pc = collsym(&pat[p..p + close - 1])
                    .map(|v| fold(v, flags))
                    .unwrap_or('\u{FF}');
                p += close + 1; // C: p = close + 2 relative to the type char
                if pc == test {
                    p += 1;
                    return match_class_tail(pat, p, not, flags, lit);
                }
                c = pat.get(p).copied().unwrap_or('\0');
                p += 1;
                if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) {
                    return lit(0);
                } else if c == ']' {
                    break;
                }
                c = fold(c, flags);
                continue;
            }
        }

        // [:class:] POSIX.2 character class (sm_loop.c:460-513).
        if c == '[' && pat.get(p) == Some(&':') {
            if let Some(close) = parse_subbracket(&pat[p..], flags) {
                p += 1;
                let ccname = dequote_pathname(&pat[p..p + close - 1]);
                let pc = is_cclass(orig_test, &ccname, flags);
                p += close + 1;
                if pc != 0 && pc != -1 {
                    p += 1;
                    return match_class_tail(pat, p, not, flags, lit);
                }
                c = pat.get(p).copied().unwrap_or('\0');
                p += 1;
                if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) {
                    return lit(0);
                } else if c == ']' {
                    break;
                }
                c = fold(c, flags);
                continue;
            }
        }

        // [.x.] POSIX.2 collating symbol (sm_loop.c:519-525).
        if c == '[' && pat.get(p) == Some(&'.') {
            if let Some(close) = parse_subbracket(&pat[p..], flags) {
                p += 1;
                cstart = collsym(&pat[p..p + close - 1]).unwrap_or('\u{FF}');
                cend = cstart;
                p += close + 1;
            }
        }

        // Backslash-quoted class char (sm_loop.c:527-534).
        if flags & FNM_NOESCAPE == 0 && c == '\\' {
            match pat.get(p) {
                None | Some('\0') => return lit(0),
                Some(&'/') if flags & FNM_PATHNAME != 0 => return lit(0),
                Some(&q) => {
                    cstart = q;
                    cend = q;
                    p += 1;
                }
            }
        }

        cstart = fold(cstart, flags);
        cend = fold(cend, flags);

        if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) {
            return lit(0);
        }

        c = fold(pat.get(p).copied().unwrap_or('\0'), flags);
        p += 1;
        if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) {
            return lit(0);
        }

        // Range `cstart-cend`, unless `-` is the last class char
        // (sm_loop.c:568-601).
        if c == '-' && pat.get(p) != Some(&']') {
            cend = pat.get(p).copied().unwrap_or('\0');
            p += 1;
            if flags & FNM_NOESCAPE == 0 && cend == '\\' {
                cend = pat.get(p).copied().unwrap_or('\0');
                p += 1;
            }
            if cend == '\0' || (cend == '/' && flags & FNM_PATHNAME != 0) {
                return lit(0);
            }
            if cend == '[' && pat.get(p) == Some(&'.') {
                if let Some(close) = parse_subbracket(&pat[p..], flags) {
                    p += 1;
                    cend = collsym(&pat[p..p + close - 1]).unwrap_or('\u{FF}');
                    p += close + 1;
                }
            }
            cend = fold(cend, flags);
            c = pat.get(p).copied().unwrap_or('\0');
            p += 1;
            // Invalid range (end < start): skip it, keep scanning
            // (sm_loop.c:593-599). RANGECMP is a byte compare in the C
            // locale regardless of forcecoll.
            if (cstart as i32) - (cend as i32) > 0 {
                if c == ']' {
                    break;
                }
                c = fold(c, flags);
                continue;
            }
            isrange = true;
        }

        if !isrange && test == cstart {
            return match_class_tail(pat, p, not, flags, lit);
        }
        if isrange && (test as i32) - (cstart as i32) >= 0 && (test as i32) - (cend as i32) <= 0 {
            return match_class_tail(pat, p, not, flags, lit);
        }
        if c == ']' {
            break;
        }
    }
    // No match: `return (!not ? 0 : p)` — a negated class that matched
    // nothing succeeds and resumes after the `]`.
    if !not {
        Brack::NoMatch
    } else {
        Brack::Match(p)
    }
}

/// sm_loop.c:614-651 `matched:` — a class item matched; skip the rest of the
/// `[...]` and return the pattern index past `]`. `p` enters pointing one
/// char past the resume point (the C code does `c = *--p` on entry).
fn match_class_tail(
    pat: &[char],
    mut p: usize,
    not: bool,
    flags: u32,
    lit: impl Fn(usize) -> Brack,
) -> Brack {
    let mut c = pat.get(p - 1).copied().unwrap_or('\0');
    p -= 1;
    loop {
        if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) {
            return lit(0);
        }
        c = pat.get(p).copied().unwrap_or('\0');
        p += 1;
        if c == '[' && matches!(pat.get(p), Some('=') | Some(':') | Some('.')) {
            if let Some(close) = parse_subbracket(&pat[p..], flags) {
                // C: p = close + 2 (past the `]`).
                p += close + 2;
            }
        } else if c == ']' {
            break;
        } else if flags & FNM_NOESCAPE == 0 && c == '\\' {
            match pat.get(p) {
                None | Some('\0') => return lit(0),
                Some(&'/') if flags & FNM_PATHNAME != 0 => return lit(0),
                _ => p += 1,
            }
        }
    }
    if not {
        Brack::NoMatch
    } else {
        Brack::Match(p)
    }
}

/// sm_loop.c:761-793 STRCOMPARE: literal compare of the rest of the pattern
/// (operator char included) against the rest of the string — used when an
/// extglob group is ill-formed.
fn strcompare(p: &[char], s: &[char]) -> bool {
    p == s
}

/// sm_loop.c:799-922 EXTMATCH. `op_pat` is the pattern starting at the
/// operator char (`?`, `*`, `+`, `@`, `!`); `op_pat[1]` is normally `(`.
fn extmatch(op_pat: &[char], s: &[char], flags: u32) -> bool {
    let xc = op_pat[0];
    // prest = PATSCAN(p + (*p == '('), pe, 0, flags): scan from just after
    // the `(` for the group's close; the result points just past `)`.
    let group_open = 1 + usize::from(op_pat.get(1) == Some(&'('));
    let Some(prest) = patscan(&op_pat[group_open..], '\0', flags).map(|i| group_open + i) else {
        return strcompare(op_pat, s);
    };

    let alternatives = |psub: usize| -> (usize, &[char]) {
        // pnext = PATSCAN(psub, pe, '|', flags): lands just past `|` or the
        // group's closing `)` (== prest).
        let pnext = patscan(&op_pat[psub..], '|', flags)
            .map(|i| psub + i)
            .unwrap_or(prest);
        (pnext, &op_pat[psub..pnext - 1])
    };
    let xflags = |srest: usize| {
        if srest > 0 {
            flags & !(FNM_PERIOD | FNM_DOTDOT)
        } else {
            flags
        }
    };

    match xc {
        '+' | '*' => {
            // sm_loop.c:830: `*()` tries zero occurrences first.
            if xc == '*' && gmatch(&op_pat[prest..], s, flags) {
                return true;
            }
            let mut psub = 2;
            loop {
                let (pnext, alt) = alternatives(psub);
                for srest in 0..=s.len() {
                    if gmatch(alt, &s[..srest], flags)
                        && (gmatch(&op_pat[prest..], &s[srest..], xflags(srest))
                            || (srest != 0 && gmatch(op_pat, &s[srest..], xflags(srest))))
                    {
                        return true;
                    }
                }
                if pnext == prest {
                    break;
                }
                psub = pnext;
            }
            false
        }
        '?' | '@' => {
            // sm_loop.c:867: `?()` tries zero occurrences first.
            if xc == '?' && gmatch(&op_pat[prest..], s, flags) {
                return true;
            }
            // sm_loop.c:876: a group ending the pattern must match the whole
            // remainder, so srest starts at the end.
            let start = if prest >= op_pat.len() { s.len() } else { 0 };
            let mut psub = 2;
            loop {
                let (pnext, alt) = alternatives(psub);
                for srest in start..=s.len() {
                    if gmatch(alt, &s[..srest], flags)
                        && gmatch(&op_pat[prest..], &s[srest..], xflags(srest))
                    {
                        return true;
                    }
                }
                if pnext == prest {
                    break;
                }
                psub = pnext;
            }
            false
        }
        '!' => {
            for srest in 0..=s.len() {
                let mut psub = 2;
                let m1;
                loop {
                    let (pnext, alt) = alternatives(psub);
                    if gmatch(alt, &s[..srest], flags) {
                        m1 = true;
                        break;
                    }
                    if pnext == prest {
                        m1 = false;
                        break;
                    }
                    psub = pnext;
                }
                if !m1 {
                    // sm_loop.c:907-911: the negation must not match a string
                    // whose first char needs explicit matching.
                    if flags & FNM_PERIOD != 0 && s.first() == Some(&'.') {
                        return false;
                    }
                    if flags & FNM_DOTDOT != 0 && sdot_or_dotdot(s) {
                        return false;
                    }
                    if gmatch(&op_pat[prest..], &s[srest..], xflags(srest)) {
                        return true;
                    }
                }
            }
            false
        }
        _ => false,
    }
}

/// sm_loop.c:GMATCH (smatch.c single-byte compile). `pat`/`s` are the
/// remaining pattern and string; position 0 of `s` is the C call's `string`.
pub(super) fn gmatch(pat: &[char], s: &[char], flags: u32) -> bool {
    let mut p = 0usize;
    let mut n = 0usize;
    while p < pat.len() {
        let c = pat[p];
        p += 1;
        let c = fold(c, flags);
        let sc = s.get(n).copied().unwrap_or('\0');

        // sm_loop.c:85-93 EXTMATCH dispatch.
        if flags & FNM_EXTMATCH != 0
            && pat.get(p) == Some(&'(')
            && matches!(c, '+' | '*' | '?' | '@' | '!')
        {
            let lflags = if n == 0 {
                flags
            } else {
                flags & !(FNM_PERIOD | FNM_DOTDOT)
            };
            return extmatch(&pat[p - 1..], &s[n..], lflags);
        }

        match c {
            '?' => {
                if sc == '\0' {
                    return false;
                }
                if flags & FNM_PATHNAME != 0 && sc == '/' {
                    return false;
                }
                if flags & FNM_PERIOD != 0
                    && sc == '.'
                    && (n == 0 || (flags & FNM_PATHNAME != 0 && s[n - 1] == '/'))
                {
                    return false;
                }
                if flags & FNM_DOTDOT != 0
                    && ((n == 0 && sdot_or_dotdot(&s[n..]))
                        || (flags & FNM_PATHNAME != 0
                            && n > 0
                            && s[n - 1] == '/'
                            && pdot_or_dotdot(&s[n..])))
                {
                    return false;
                }
                n += 1;
            }
            '\\' => {
                // sm_loop.c:121-138: trailing `\` matches a trailing `\`.
                if p == pat.len() && sc == '\\' && n + 1 == s.len() {
                    n += 1;
                    continue;
                }
                if p == pat.len() {
                    return false;
                }
                if flags & FNM_NOESCAPE == 0 {
                    let e = fold(pat[p], flags);
                    p += 1;
                    if fold(sc, flags) != e {
                        return false;
                    }
                } else if fold(sc, flags) != c {
                    return false;
                }
                n += 1;
            }
            '*' => {
                if flags & FNM_PERIOD != 0
                    && sc == '.'
                    && (n == 0 || (flags & FNM_PATHNAME != 0 && s[n - 1] == '/'))
                {
                    return false;
                }
                if flags & FNM_DOTDOT != 0
                    && ((n == 0 && sdot_or_dotdot(&s[n..]))
                        || (flags & FNM_PATHNAME != 0
                            && n > 0
                            && s[n - 1] == '/'
                            && pdot_or_dotdot(&s[n..])))
                {
                    return false;
                }
                if p == pat.len() {
                    return true;
                }

                // sm_loop.c:168-228: collapse the following `?`/`*` run.
                let mut c = pat[p];
                p += 1;
                while c == '?' || c == '*' {
                    let sc = s.get(n).copied().unwrap_or('\0');
                    if flags & FNM_PATHNAME != 0 && sc == '/' {
                        return false;
                    }
                    if flags & FNM_EXTMATCH != 0 && c == '?' && pat.get(p) == Some(&'(') {
                        // `?(` inside a run: try the group; on failure skip
                        // it and continue the run (sm_loop.c:176-191).
                        if extmatch(&pat[p - 1..], &s[n..], flags) {
                            return true;
                        }
                        p = patscan(&pat[p + 1..], '\0', flags)
                            .map(|i| p + 1 + i)
                            .unwrap_or(pat.len());
                    } else if c == '?' {
                        if sc == '\0' {
                            return false;
                        }
                        n += 1;
                    }
                    if flags & FNM_EXTMATCH != 0 && c == '*' && pat.get(p) == Some(&'(') {
                        // `*(` inside a run: try the group at every position
                        // (sm_loop.c:206-224); on failure skip it.
                        for newn in n..s.len() {
                            if extmatch(&pat[p - 1..], &s[newn..], flags) {
                                return true;
                            }
                        }
                        p = patscan(&pat[p + 1..], '\0', flags)
                            .map(|i| p + 1 + i)
                            .unwrap_or(pat.len());
                    }
                    if p == pat.len() {
                        break;
                    }
                    c = pat[p];
                    p += 1;
                }

                // sm_loop.c:249-250: the run reached the end of the pattern.
                if p == pat.len() && (c == '?' || c == '*') {
                    return true;
                }

                // sm_loop.c:255-261: string exhausted with `!`/`?` group
                // next — the negation inverts the result.
                if n == s.len()
                    && flags & FNM_EXTMATCH != 0
                    && (c == '!' || c == '?')
                    && pat.get(p) == Some(&'(')
                {
                    let m = extmatch(&pat[p - 1..], &s[n..], flags);
                    return if c == '!' { !m } else { m };
                }

                // sm_loop.c:268-275: `*/...` — consume the name to its next
                // slash, then match the rest past it.
                if c == '/' && flags & FNM_PATHNAME != 0 {
                    while n < s.len() && s[n] != '/' {
                        n += 1;
                    }
                    if n < s.len() && s[n] == '/' && gmatch(&pat[p..], &s[n + 1..], flags) {
                        return true;
                    }
                    return false;
                }

                // sm_loop.c:277-325: general case — try the rest of the
                // pattern at each position up to the next `/` (or end).
                // The `ends` backtracking cursor is elided: it does not
                // change the accepted set, only the retry order.
                let c1 = if flags & FNM_NOESCAPE == 0 && c == '\\' {
                    fold(pat.get(p).copied().unwrap_or('\0'), flags)
                } else {
                    c
                };
                let endp = if flags & FNM_PATHNAME != 0 {
                    s[n..]
                        .iter()
                        .position(|&b| b == '/')
                        .map(|i| n + i)
                        .unwrap_or(s.len())
                } else {
                    s.len()
                };
                for k in n..endp {
                    if flags & FNM_EXTMATCH == 0 && c != '[' && fold(s[k], flags) != c1 {
                        continue;
                    }
                    if flags & FNM_EXTMATCH != 0
                        && pat.get(p) != Some(&'(')
                        && !matches!(c, '?' | '*' | '+' | '@' | '!')
                        && c != '['
                        && fold(s[k], flags) != c1
                    {
                        continue;
                    }
                    if gmatch(&pat[p - 1..], &s[k..], flags & !(FNM_PERIOD | FNM_DOTDOT)) {
                        return true;
                    }
                }
                return false;
            }
            '[' => {
                if sc == '\0' || n == s.len() {
                    return false;
                }
                if flags & FNM_PERIOD != 0
                    && sc == '.'
                    && (n == 0 || (flags & FNM_PATHNAME != 0 && s[n - 1] == '/'))
                {
                    return false;
                }
                if sc == '/' && flags & FNM_PATHNAME != 0 {
                    return false;
                }
                if flags & FNM_DOTDOT != 0
                    && ((n == 0 && sdot_or_dotdot(&s[n..]))
                        || (flags & FNM_PATHNAME != 0
                            && n > 0
                            && s[n - 1] == '/'
                            && pdot_or_dotdot(&s[n..])))
                {
                    return false;
                }
                match brackmatch(&pat[p..], sc, flags) {
                    Brack::Match(off) => {
                        p += off;
                        n += 1;
                    }
                    Brack::LiteralOpen => {
                        // `[` consumed as a literal (sc == '['); p stays just
                        // after the `[` (C returns savep).
                        n += 1;
                    }
                    Brack::NoMatch => return false,
                }
            }
            _ => {
                if c != fold(sc, flags) {
                    return false;
                }
                n += 1;
            }
        }
    }

    if n == s.len() {
        return true;
    }
    // sm_loop.c:369-371: FNM_LEADING_DIR accepts `foo*` == `foo/bar`.
    if flags & FNM_LEADING_DIR != 0 && s[n] == '/' {
        return true;
    }
    false
}
