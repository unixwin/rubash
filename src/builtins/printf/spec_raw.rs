/// Stack-backed raw directive accumulator: avoids heap-allocating `spec.raw`
/// on every valid non-time `%s`/`%d`/`%x` directive while preserving exact raw
/// text for truncated or invalid `%(...)` directives.
pub(super) struct StackRaw {
    buf: [u8; 32],
    len: usize,
    spill: Option<String>,
}

impl StackRaw {
    #[inline]
    pub(super) fn new() -> Self {
        let mut buf = [0u8; 32];
        buf[0] = b'%';
        Self {
            buf,
            len: 1,
            spill: None,
        }
    }

    #[inline]
    pub(super) fn push_char(&mut self, ch: char) {
        if let Some(ref mut s) = self.spill {
            s.push(ch);
            return;
        }
        let mut enc = [0u8; 4];
        let bytes = ch.encode_utf8(&mut enc).as_bytes();
        if self.len + bytes.len() <= self.buf.len() {
            self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        } else {
            let mut s = String::with_capacity(self.len + bytes.len() + 16);
            s.push_str(std::str::from_utf8(&self.buf[..self.len]).unwrap_or("%"));
            s.push(ch);
            self.spill = Some(s);
        }
    }

    pub(super) fn into_string(self) -> String {
        if let Some(s) = self.spill {
            s
        } else {
            std::str::from_utf8(&self.buf[..self.len])
                .unwrap_or("%")
                .to_string()
        }
    }

    pub(super) fn into_rescan_after_percent(self) -> String {
        if let Some(s) = self.spill {
            s[1..].to_string()
        } else {
            std::str::from_utf8(&self.buf[1..self.len])
                .unwrap_or("")
                .to_string()
        }
    }
}

/// Read an inline ASCII decimal width/precision without heap allocation when
/// it fits in `i32`. Mirrors `digits.parse::<usize>().ok()` + `i32::try_from`:
/// returns `(Some(val), None)` for an in-range `i32`, `(None, Some(digits))`
/// when digits fit in `usize` but exceed `i32::MAX`, and `(None, None)` when
/// no digits were present or they overflowed `usize`.
pub(super) fn read_i32_or_overflow<I>(
    chars: &mut std::iter::Peekable<I>,
    raw: &mut StackRaw,
) -> (Option<i32>, Option<String>)
where
    I: Iterator<Item = char>,
{
    let mut saw_digit = false;
    let mut val: usize = 0;
    let mut usize_overflowed = false;
    let mut digit_buf = [0u8; 32];
    let mut digit_len = 0usize;
    let mut overflow_str: Option<String> = None;

    while let Some(ch) = chars.peek().copied() {
        if !ch.is_ascii_digit() {
            break;
        }
        saw_digit = true;
        raw.push_char(ch);
        chars.next();
        if usize_overflowed {
            // Keep the whole run: it is the overflow diagnostic's text.
            if let Some(ref mut s) = overflow_str {
                s.push(ch);
            }
            continue;
        }
        let d = (ch as u8 - b'0') as usize;
        match val.checked_mul(10).and_then(|v| v.checked_add(d)) {
            Some(next) => {
                val = next;
                if let Some(ref mut s) = overflow_str {
                    s.push(ch);
                } else if digit_len < digit_buf.len() {
                    digit_buf[digit_len] = ch as u8;
                    digit_len += 1;
                } else {
                    let mut s = String::with_capacity(digit_len + 8);
                    s.push_str(std::str::from_utf8(&digit_buf[..digit_len]).unwrap_or(""));
                    s.push(ch);
                    overflow_str = Some(s);
                }
            }
            None => {
                // A digit run that does not even fit usize
                // (`%99999999999999999999s`) is the same overflow as one
                // past i32: decodeint's ckd_mul fails long before.
                usize_overflowed = true;
                let mut s = overflow_str.take().unwrap_or_else(|| {
                    let mut s = String::with_capacity(digit_len + 8);
                    s.push_str(std::str::from_utf8(&digit_buf[..digit_len]).unwrap_or(""));
                    s
                });
                s.push(ch);
                overflow_str = Some(s);
            }
        }
    }

    if !saw_digit {
        return (None, None);
    }
    if usize_overflowed {
        return (None, overflow_str);
    }
    match i32::try_from(val) {
        Ok(w) => (Some(w), None),
        Err(_) => {
            let digits = overflow_str.unwrap_or_else(|| {
                std::str::from_utf8(&digit_buf[..digit_len])
                    .unwrap_or("")
                    .to_string()
            });
            (None, Some(digits))
        }
    }
}
