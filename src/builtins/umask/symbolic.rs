//! Symbolic `umask` mode parsing and formatting helpers.

use std::io::{self, Write};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SymbolicModeError {
    Operator(char),
    Character(char),
}

const PERM_BYTES: [&[u8]; 8] = [b"", b"x", b"w", b"wx", b"r", b"rx", b"rw", b"rwx"];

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
    let bytes = mode.as_bytes();
    let mut s = 0usize;

    loop {
        // Parse the `who` portion of the symbolic mode clause.
        let mut who = 0u32;
        while let Some(&b) = bytes.get(s) {
            match b {
                b'u' => who |= 0o700,
                b'g' => who |= 0o070,
                b'o' => who |= 0o007,
                b'a' => who |= 0o777,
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
            let op = match bytes.get(s).copied() {
                Some(op @ (b'+' | b'-' | b'=')) => {
                    s += 1;
                    op
                }
                Some(_) => {
                    let ch = mode[s..].chars().next().unwrap_or('\0');
                    return Err(SymbolicModeError::Operator(ch));
                }
                None => return Err(SymbolicModeError::Operator('\0')),
            };

            while let Some(&b) = bytes.get(s) {
                match b {
                    // Copy specifications assign (not OR) the referenced
                    // class's initial permissions, expanded to all classes.
                    b'u' => perm = copy_class(initial_bits, 0o400, 0o200, 0o100),
                    b'g' => perm = copy_class(initial_bits, 0o040, 0o020, 0o010),
                    b'o' => perm = copy_class(initial_bits, 0o004, 0o002, 0o001),
                    b'r' => perm |= 0o444,
                    b'w' => perm |= 0o222,
                    // X acts as x only when the initial bits carry execute
                    // permission; otherwise it is consumed as a no-op.
                    b'X' => {
                        if initial_bits & 0o111 != 0 {
                            perm |= 0o111;
                        }
                    }
                    b'x' => perm |= 0o111,
                    // setuid/setgid/sticky are accepted but cannot survive
                    // the `perm &= who` mask below (who is IRWX only).
                    b's' => perm |= 0o6000,
                    b't' => perm |= 0o1000,
                    _ => break,
                }
                s += 1;
            }

            perm &= who;
            match op {
                b'+' => bits |= perm,
                b'-' => bits &= !perm,
                b'=' => {
                    bits &= !who;
                    bits |= perm;
                }
                _ => unreachable!("validated symbolic umask operator"),
            }

            match bytes.get(s).copied() {
                None => return Ok((!bits) & 0o777),
                Some(b',') => {
                    s += 1;
                    break;
                }
                Some(b'+' | b'-' | b'=') => continue,
                Some(_) => {
                    let ch = mode[s..].chars().next().unwrap_or('\0');
                    return Err(SymbolicModeError::Character(ch));
                }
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

/// Write `[prefix]u=...,g=...,o=...\n` directly from a 32-byte stack buffer
/// with zero heap allocations.
pub(super) fn write_symbolic_mask<W: Write>(
    mask: u32,
    reusable_prefix: bool,
    stdout: &mut W,
) -> io::Result<()> {
    let allowed = (!mask) & 0o777;
    let u = PERM_BYTES[((allowed & 0o700) >> 6) as usize];
    let g = PERM_BYTES[((allowed & 0o070) >> 3) as usize];
    let o = PERM_BYTES[(allowed & 0o007) as usize];
    // Max length: "umask -S u=rwx,g=rwx,o=rwx\n" = 27 bytes.
    let mut buf = [0u8; 32];
    let mut len = 0usize;
    let mut push = |bytes: &[u8]| {
        buf[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
    };
    if reusable_prefix {
        push(b"umask -S ");
    }
    push(b"u=");
    push(u);
    push(b",g=");
    push(g);
    push(b",o=");
    push(o);
    push(b"\n");
    stdout.write_all(&buf[..len])
}
