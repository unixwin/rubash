# C100 · Bash 5.4-devel wave 2 strays A

The starting point was `origin/main` at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`.
A fresh build on unmodified main diverged on all four probes. The reference
build of the pinned `third_party/bash` revision `9c465866` (GNU Bash 5.3.20)
reproduced the 5.3 column both with `-c` and with script files. The 5.4
targets come from the supplied T73 captures.

## Probes

Each script ran in its own process with `--noprofile --norc`, then `-r` for
B28 and B29 only, then `-c SCRIPT p`. Stdin was empty. Each run had a fresh
HOME and working directory, `PATH=/usr/bin:/bin`, `LC_ALL=C`, `TZ=UTC` and
`TERM=dumb`. Results are JSON triples of stdout, stderr and exit status.

| Item | Script | Main and GNU 5.3.20 |
| --- | --- | --- |
| B09 | `BASH_COMPAT=42; s="<"; echo "${s//</\&lt;}"` | `["&lt;\n","",0]` |
| B10 | `[[ - == [a-[:digit:]] ]]` | `["","",1]` |
| B28 | `hash -p ls z` | `["","",0]` |
| B29 | `BASH_CMDS[z]=ls` | `["","",0]` |

B09 uses one literal backslash before the ampersand after decoding the
brief's Markdown escapes. The target stdout bytes are `5c 26 6c 74 3b 0a`.

## Semantic owners

The following source locations refer to the pinned 5.3.20 tree. The ledger
IDs identify the corresponding 5.4-devel changes.

* B09 (`2cdb2f9b`) — `subst.c:9362 parameter_brace_patsub` branches on
  compatibility level and outer quoting at lines 9430–9444.
  `subst.c:3891 quote_string_for_repl` and `subst.c:9152 shouldexp_replacement`
  describe how protected characters reach the match substitution pass.
* B10 (`6edfd0bf`) — `lib/glob/sm_loop.c:398 BRACKMATCH` handles a class
  as a member at line 460 but the range logic at line 568 can take its
  opening bracket as an endpoint. `lib/glob/sm_loop.c:383 PARSE_SUBBRACKET`
  defines where the class terminates.
* B28 (`edeabcfb`) — `builtins/hash.def:81 hash_builtin` performs the
  restricted pathname check after usage, reset and target listing.
* B29 (`edeabcfb`) — `variables.c:1715 assign_hashcmd` is the live
  `BASH_CMDS` setter. Both restrictions use the diagnostic form from
  `builtins/common.c:286 sh_restricted`.
