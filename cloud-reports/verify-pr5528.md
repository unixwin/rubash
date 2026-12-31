# Independent verification of [rubash #5528](https://github.com/unixwin/rubash/pull/5528)

**PASS.** Six scripts reproduced marker bytes on current main. The fetched head restored literal backslashes or dollar signs in all six. The other six scripts retained identical stdout, stderr and exit status.

## Revisions and scope

- Current main `305f14c0d43e6380fdd6825da6b3515f0367f0a2`
- PR head `ba56b521fcb8caf9112887b25f5d839cd4f025f6` fetched with `git fetch origin pull/5528/head`
- Merge base `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`

I read the description and full three-dot diff before testing. The heredoc pass now copies closed substitution spans while folding line continuations. The shared command scanner peeks at one character instead of copying the remaining input. The third file adds regression tests. I compared the two tips directly, so other changes since their common ancestor are also present in this comparison. This checks behavior only. I did not measure speed or run the full suite.

## Integration tests

I ran `cargo test --locked --test heredoc_substitution_backslash` with Cargo 1.101.0 on each checkout, rebuilding the debug binary before running the probes. Main lacked the new test file, so I exported it from the head with git show and verified byte identity with cmp after switching. Main's production source was unchanged.

| tests/heredoc_substitution_backslash.rs | Passed | Failed | Ignored |
|---|---:|---:|---:|
| Main | 1 | 5 | 0 |
| Head | 6 | 0 | 0 |

Only `continuation_inside_substitution` passed on main. The failures were `arithmetic_and_backquote`, `backquote_inside_param_default`, `backquote_quoted_runs`, `comsub_quoted_runs` and `heredoc_in_backquote`.

## File probes

Run `python3 cloud-reports/verify-pr5528/run.py target/debug/rubash` from the repository root with the scripts available. I used the same temporary copy of the runner and scripts on both revisions. Each script ran separately with HOME=/home/x, LC_ALL=C and PATH=/usr/bin:/bin.

System comparison **UNCALIBRATED** — `/bin/bash`, GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu). Its results matched the head column byte for byte on all 12 files. This does not establish compatibility with the project's designated 5.3.x build.

Each cell gives Python `(stdout bytes, stderr bytes, exit status)`. Multiplication denotes exact byte repetition.

| Script | Shape | Main | Head |
|---|---|---|---|
| [01](verify-pr5528/01.sh) | Backquoted slash pair | `(b'\x14\n', b'', 0)` | `(b'\\\n', b'', 0)` |
| [02](verify-pr5528/02.sh) | Escaped HOME | `(b'\x1fHOME\n', b'', 0)` | `(b'$HOME\n', b'', 0)` |
| [03](verify-pr5528/03.sh) | Four embedded slashes in backquotes | `(b'ab\x14\x14cd\n', b'', 0)` | `(b'ab\\\\cd\n', b'', 0)` |
| [04](verify-pr5528/04.sh) | Single escaped dollar in backquotes | `(b'$\n', b'', 0)` | `(b'$\n', b'', 0)` |
| [05](verify-pr5528/05.sh) | Dollar inside formatted text | `(b'[a\x1fb]\n', b'', 0)` | `(b'[a$b]\n', b'', 0)` |
| [06](verify-pr5528/06.sh) | Literal arithmetic syntax | `(b'\x1f((2+3))\n', b'', 0)` | `(b'$((2+3))\n', b'', 0)` |
| [07](verify-pr5528/07.sh) | Nested command substitution | `(b'\x1fHOME\n', b'', 0)` | `(b'$HOME\n', b'', 0)` |
| [08](verify-pr5528/08.sh) | Backquote dollar expansion | `(b'/home/x\n', b'', 0)` | `(b'/home/x\n', b'', 0)` |
| [09](verify-pr5528/09.sh) | Quoted delimiter | `(b'$(printf %s "\\$HOME")\n', b'', 0)` | `(b'$(printf %s "\\$HOME")\n', b'', 0)` |
| [10](verify-pr5528/10.sh) | Tab-stripping delimiter | `(b'ok $HOME\n', b'', 0)` | `(b'ok $HOME\n', b'', 0)` |
| [11](verify-pr5528/11.sh) | Long UTF-8 span and escaped suffix | `(b'\xcf\x80' + b'\xc3\xbc'*75 + b'$HOME\n', b'', 0)` | `(b'\xcf\x80' + b'\xc3\xbc'*75 + b'$HOME\n', b'', 0)` |
| [12](verify-pr5528/12.sh) | Inner stderr and exit 7 | `(b'out $HOME\n', b'err', 0)` | `(b'out $HOME\n', b'err', 0)` |

In 01 and 03, each backslash expected in the output became 0x14 on main. In 02, 05, 06 and 07, 0x1f replaced the dollar sign. Cases 04 and 08 show that some backquote escapes already worked.

The four neighboring cases (09–12) preserved literal source under a quoted delimiter, stripped the leading tab with `<<-`, resumed outer escaping after a substitution longer than 64 characters, and kept the inner diagnostic separate from stdout. In 12 the outer cat succeeded despite the inner exit 7.
