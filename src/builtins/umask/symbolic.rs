//! Symbolic `umask` mode parsing and formatting helpers.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SymbolicModeError {
    Operator(char),
    Character(char),
}

// Port of GNU bash 5.3 builtins/umask.def parse_symbolic_mode: `mode` is a
// chmod-style symbolic spec applied to the allowed-permission bits (the
// complement of the mask).  A clause is `who op action`; after an op is
// applied, a following + - or = continues the SAME who with a fresh perm
// set (the goto start_op continuation), and a comma restarts who parsing.
// Actions accept rwxXst (s/t bits are masked away by who for umask) and
// the copy specifications u/g/o, which assign that class's permissions
// from the INITIAL bits expanded to all classes.
pub(super) fn parse_symbolic_mask(mode: &str, current_mask: u32) -> Result<u32, SymbolicModeError> {
    let initial_bits = (!current_mask) & 0o777;
    let mut bits = initial_bits;
    let chars: Vec<char> = mode.chars().collect();
    let mut s = 0usize;

    loop {
        // Parse the `who` portion of the symbolic mode clause.
        let mut who = 0u32;
        while let Some(&c) = chars.get(s) {
            match c {
                'u' => who |= 0o700,
                'g' => who |= 0o070,
                'o' => who |= 0o007,
                'a' => who |= 0o777,
                _ => break,
            }
            s += 1;
        }
        // The default `who` is `a`.
        if who == 0 {
            who = 0o777;
        }

        // start_op: parse one operator and its action list, apply it, then
        // continue with the same `who` while the next character is another
        // operator.
        loop {
            let mut perm = 0u32;
            let op = chars.get(s).copied().unwrap_or('\0');
            s += 1;
            if !matches!(op, '+' | '-' | '=') {
                return Err(SymbolicModeError::Operator(op));
            }

            while let Some(&c) = chars.get(s) {
                match c {
                    // Copy specifications assign (not OR) the referenced
                    // class's initial permissions, expanded to all classes.
                    'u' => perm = copy_class(initial_bits, 0o400, 0o200, 0o100),
                    'g' => perm = copy_class(initial_bits, 0o040, 0o020, 0o010),
                    'o' => perm = copy_class(initial_bits, 0o004, 0o002, 0o001),
                    'r' => perm |= 0o444,
                    'w' => perm |= 0o222,
                    // X acts as x only when the initial bits carry execute
                    // permission; otherwise it is consumed as a no-op.
                    'X' => {
                        if initial_bits & 0o111 != 0 {
                            perm |= 0o111;
                        }
                    }
                    'x' => perm |= 0o111,
                    // setuid/setgid/sticky are accepted but cannot survive
                    // the `perm &= who` mask below (who is IRWX only).
                    's' => perm |= 0o6000,
                    't' => perm |= 0o1000,
                    _ => break,
                }
                s += 1;
            }

            perm &= who;
            match op {
                '+' => bits |= perm,
                '-' => bits &= !perm,
                '=' => {
                    bits &= !who;
                    bits |= perm;
                }
                _ => unreachable!("validated symbolic umask operator"),
            }

            match chars.get(s) {
                None => return Ok((!bits) & 0o777),
                Some(',') => {
                    s += 1;
                    break;
                }
                Some('+' | '-' | '=') => continue,
                Some(&c) => return Err(SymbolicModeError::Character(c)),
            }
        }
    }
}

fn copy_class(initial_bits: u32, read: u32, write: u32, exec: u32) -> u32 {
    let mut bits = 0;
    if initial_bits & read != 0 {
        bits |= 0o444;
    }
    if initial_bits & write != 0 {
        bits |= 0o222;
    }
    if initial_bits & exec != 0 {
        bits |= 0o111;
    }
    bits
}

pub(super) fn symbolic_mask(mask: u32) -> String {
    let allowed = (!mask) & 0o777;
    format!(
        "u={},g={},o={}",
        class_permissions((allowed & 0o700) >> 6),
        class_permissions((allowed & 0o070) >> 3),
        class_permissions(allowed & 0o007)
    )
}

fn class_permissions(bits: u32) -> String {
    let mut permissions = String::new();
    if bits & 0o4 != 0 {
        permissions.push('r');
    }
    if bits & 0o2 != 0 {
        permissions.push('w');
    }
    if bits & 0o1 != 0 {
        permissions.push('x');
    }
    permissions
}
