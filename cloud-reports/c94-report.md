# C94 · Current-shell substitution and option state

The baseline is unmodified `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The only 5.4 targets here are the supplied T73 observations at `fbf370326d`. GNU Bash 5.3.20 remains the reference elsewhere.

## Probe results

I ran the printed script strings literally. B49 and B51 start the substitution with a space. B51 appears as a single semicolon-separated line in the supplied block. Each row used a fresh `rubash --noprofile --norc -c "$script" p` with empty stdin and a new working directory as `HOME`. The other environment entries were `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC`, and `TERM=dumb`. Each JSON triple records stdout, stderr, and exit status. The comparison used the original bytes of the two streams separately.

```sh
printf '<%s>' "${; x=1; echo X; }" "$x"
PS4='${ set +x; }'; set -x; :; echo done
set -v; : "${ :; }"; [[ $SHELLOPTS == *verbose* ]]
```

| Probe | Unmodified main | 5.4-devel target |
| --- | --- | --- |
| F01 | `["","p: line 1: ${; x=1; echo X; }: bad substitution\n",1]` | `["<X\n><1>","",0]` |
| B49 | `["done\n",":\necho done\n",0]` | `["done\n",":\n",0]` |
| B51 | `["","",0]` | `["","",0]` |

## Source and scope

For the 5.3 reference I built the pinned `third_party/bash` at `9c465866` on Linux. WSL was unavailable. Separate script-file runs named `p` under GNU Bash 5.3.20 reproduced the main triples above for F01 and B49 and `["","",1]` for B51. Rubash's script-file runs matched its `-c` results. The 5.4 expectations come from the supplied ledger.

- **F01** (`8ea1a222`). In 5.3, `parser.h:85 FUNSUB_CHAR`, `parse.y:5305 read_token_word` and `parse.y:4451 parse_comsub` classify the opener. `subst.c:10464 param_expand` dispatches to `subst.c:6925 function_substitute`, which captures stdout or reads local `REPLY`. `subst.c:6682 read_comsub` strips trailing newlines at line 6775. The new semicolon opener needs the same current-shell body and stdout capture with the newline trimming skipped.
- **B49** (`19133527`). `print_cmd.c:445 indirection_level_string` temporarily disables tracing around `parse.y:6265 decode_prompt_string` and re-enables it if previously set. The 5.4 result requires the explicit change through `flags.c:226 change_flag` to outlive that suppression. In Rubash the read-only PS4 expansion evaluates the body in a clone, so its option change is lost.
- **B51** (`2d4ba0c6`) was already aligned. The option observed after `subst.c:6925 function_substitute` already includes `verbose` in Rubash. No B51 code change is needed.
