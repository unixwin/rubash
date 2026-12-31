# C39 · The `shopt` option matrix

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

**264 fresh scripts · 213 MATCH · 51 DIFFERENCE.** Both shells agreed on the defaults of all 57 shared names. Rubash also listed `array_expand_once` and `bash_source_fullpath`. Both were off. The system shell rejected those names.

The clearest expansion difference came from passing an extended pattern through a variable with `extglob` off. Rubash kept the word literal in all of those trials. Bash dropped it under `nullglob` and rejected it under `failglob`. The other notable path difference involved `**` following a wildcard that selected a directory symlink.

[Option matrix](#option-matrix) · [Output forms](#output-forms) · [Invalid arguments](#invalid-arguments) · [Interactions](#interactions) · [Globstar depth](#globstar-depth) · [Dossiers](#dossiers) · [Replay](#replay)

| Family | Scripts | MATCH | DIFFERENCE |
|---|---:|---:|---:|
| Individual defaults | 59 | 57 | 2 |
| Set and exercise | 59 | 44 | 15 |
| Unset and exercise | 59 | 44 | 15 |
| Output, status and state changes | 30 | 22 | 8 |
| Invalid arguments | 19 | 18 | 1 |
| Three-option interactions | 16 | 10 | 6 |
| Globstar depth and traversal | 16 | 15 | 1 |
| Startup flags, history and array controls | 6 | 3 | 3 |
| **Total** | **264** | **213** | **51** |

Each script contributes exactly one verdict. MATCH requires identical stdout bytes, stderr bytes and integer exit status. A shared diagnostic or nonzero status can therefore match. The totals describe these runs and do not certify compatibility with the project’s reference build.

| Differing fields | Scripts |
|---|---:|
| status | 1 |
| stderr | 11 |
| stdout | 20 |
| stdout + stderr | 10 |
| stdout + stderr + status | 9 |

In seven probes the only discrepancy was one or more BEL bytes in stderr. Each of those dossiers includes an extra one-keystroke control. The status-only case was `unset-globasciiranges`. Repeated observations of one symptom count separately.

## Option matrix

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

Rubash listed 59 names and Bash listed 57. Both had 13 enabled. Each `default-` script used `shopt -p NAME` in a fresh noninteractive process. Its row and status were checked against the full listing from that same shell. “Invalid” means the option name produced a diagnostic.

Each `set-` and `unset-` pair performs the same operation after an explicit `-s` or `-u` request. The last column describes the observed effect in set → unset order. Unqualified observations apply to both shells. Click a verdict for its script or a D number for its dossier. The [input manifest](c39-shopt-battery/cases.json) supplies terminal keystrokes for interactive cases.

R denotes Rubash and B denotes the labeled system Bash throughout.

| Option | Startup R / B | Default | Set | Unset | Observed operation, set → unset |
|---|---|---|---|---|---|
| `array_expand_once` | off / invalid | [DIFFERENCE](c39-shopt-battery/probes/default-array_expand_once.sh) [D01](#d01) | [DIFFERENCE](c39-shopt-battery/probes/set-array_expand_once.sh) [D02](#d02) | [DIFFERENCE](c39-shopt-battery/probes/unset-array_expand_once.sh) [D03](#d03) | Rubash retains → removes the keyed element. Bash rejects both requests. |
| `assoc_expand_once` | off / off | [MATCH](c39-shopt-battery/probes/default-assoc_expand_once.sh) | [MATCH](c39-shopt-battery/probes/set-assoc_expand_once.sh) | [MATCH](c39-shopt-battery/probes/unset-assoc_expand_once.sh) | The original key holds `3` → `4` after the deferred `let` update. |
| `autocd` | off / off | [MATCH](c39-shopt-battery/probes/default-autocd.sh) | [MATCH](c39-shopt-battery/probes/set-autocd.sh) | [MATCH](c39-shopt-battery/probes/unset-autocd.sh) | Entering `sky` changes directory → command lookup fails. |
| `bash_source_fullpath` | off / invalid | [DIFFERENCE](c39-shopt-battery/probes/default-bash_source_fullpath.sh) [D04](#d04) | [DIFFERENCE](c39-shopt-battery/probes/set-bash_source_fullpath.sh) [D05](#d05) | [DIFFERENCE](c39-shopt-battery/probes/unset-bash_source_fullpath.sh) [D06](#d06) | Rubash reports absolute → relative source names. Bash diagnoses both requests and reports relative. |
| `cdable_vars` | off / off | [MATCH](c39-shopt-battery/probes/default-cdable_vars.sh) | [MATCH](c39-shopt-battery/probes/set-cdable_vars.sh) | [MATCH](c39-shopt-battery/probes/unset-cdable_vars.sh) | `cd place` resolves to `sky` → lookup fails. |
| `cdspell` | off / off | [MATCH](c39-shopt-battery/probes/default-cdspell.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-cdspell.sh) [D07](#d07) | [MATCH](c39-shopt-battery/probes/unset-cdspell.sh) | Bash corrects `syk` → fails. Rubash fails both times. |
| `checkhash` | off / off | [MATCH](c39-shopt-battery/probes/default-checkhash.sh) | [MATCH](c39-shopt-battery/probes/set-checkhash.sh) | [DIFFERENCE](c39-shopt-battery/probes/unset-checkhash.sh) [D08](#d08) | Bash finds `basename` → tries the stale path. Rubash prints `b` both times. |
| `checkjobs` | off / off | [MATCH](c39-shopt-battery/probes/default-checkjobs.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-checkjobs.sh) [D09](#d09) | [MATCH](c39-shopt-battery/probes/unset-checkjobs.sh) | The first exit lists the job and defers → exits immediately. Listing spacing differs. |
| `checkwinsize` | on / on | [MATCH](c39-shopt-battery/probes/default-checkwinsize.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-checkwinsize.sh) [D10](#d10) | [MATCH](c39-shopt-battery/probes/unset-checkwinsize.sh) | Bash reports `23 92` → `3 7`. Rubash keeps `3 7`. |
| `cmdhist` | on / on | [MATCH](c39-shopt-battery/probes/default-cmdhist.sh) | [MATCH](c39-shopt-battery/probes/set-cmdhist.sh) | [MATCH](c39-shopt-battery/probes/unset-cmdhist.sh) | The multi-line `if` occupies one → four history entries. |
| `compat31` | off / off | [MATCH](c39-shopt-battery/probes/default-compat31.sh) | [MATCH](c39-shopt-battery/probes/set-compat31.sh) | [MATCH](c39-shopt-battery/probes/unset-compat31.sh) | A quoted regex anchor matches → misses. |
| `compat32` | off / off | [MATCH](c39-shopt-battery/probes/default-compat32.sh) | [MATCH](c39-shopt-battery/probes/set-compat32.sh) | [MATCH](c39-shopt-battery/probes/unset-compat32.sh) | `[[ z < Z ]]` fails → succeeds in US collation. |
| `compat40` | off / off | [MATCH](c39-shopt-battery/probes/default-compat40.sh) | [MATCH](c39-shopt-battery/probes/set-compat40.sh) | [MATCH](c39-shopt-battery/probes/unset-compat40.sh) | `[[ a > B ]]` succeeds → fails in US collation. |
| `compat41` | off / off | [MATCH](c39-shopt-battery/probes/default-compat41.sh) | [MATCH](c39-shopt-battery/probes/set-compat41.sh) | [MATCH](c39-shopt-battery/probes/unset-compat41.sh) | Quoting a closing brace in POSIX mode prints `'}'` → `''}`. |
| `compat42` | off / off | [MATCH](c39-shopt-battery/probes/default-compat42.sh) | [MATCH](c39-shopt-battery/probes/set-compat42.sh) | [MATCH](c39-shopt-battery/probes/unset-compat42.sh) | Quoted replacement prints `a'w'e` → `awe`. |
| `compat43` | off / off | [MATCH](c39-shopt-battery/probes/default-compat43.sh) | [MATCH](c39-shopt-battery/probes/set-compat43.sh) | [MATCH](c39-shopt-battery/probes/unset-compat43.sh) | A function breaks its caller’s loop → diagnoses `break` and continues. |
| `compat44` | off / off | [MATCH](c39-shopt-battery/probes/default-compat44.sh) | [MATCH](c39-shopt-battery/probes/set-compat44.sh) | [MATCH](c39-shopt-battery/probes/unset-compat44.sh) | A subshell stops at `break` → diagnoses it and prints `inside`. |
| `complete_fullquote` | on / on | [MATCH](c39-shopt-battery/probes/default-complete_fullquote.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-complete_fullquote.sh) [D11](#d11) | [DIFFERENCE](c39-shopt-battery/probes/unset-complete_fullquote.sh) [D12](#d12) | Bash completes through `$D` and reports the flag on in both. Rubash leaves the prefix and reports on → off. |
| `direxpand` | off / off | [MATCH](c39-shopt-battery/probes/default-direxpand.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-direxpand.sh) [D13](#d13) | [DIFFERENCE](c39-shopt-battery/probes/unset-direxpand.sh) [D14](#d14) | Bash inserts the absolute directory → keeps `$D`. Rubash leaves the prefix. |
| `dirspell` | off / off | [MATCH](c39-shopt-battery/probes/default-dirspell.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-dirspell.sh) [D15](#d15) | [DIFFERENCE](c39-shopt-battery/probes/unset-dirspell.sh) [D16](#d16) | Bash corrects the directory → leaves the typo. Rubash leaves it in both. |
| `dotglob` | off / off | [MATCH](c39-shopt-battery/probes/default-dotglob.sh) | [MATCH](c39-shopt-battery/probes/set-dotglob.sh) | [MATCH](c39-shopt-battery/probes/unset-dotglob.sh) | The star includes → omits `.twig`. |
| `execfail` | off / off | [MATCH](c39-shopt-battery/probes/default-execfail.sh) | [MATCH](c39-shopt-battery/probes/set-execfail.sh) | [MATCH](c39-shopt-battery/probes/unset-execfail.sh) | Failed `exec` reaches `survived` → exits 127. |
| `expand_aliases` | off / off | [MATCH](c39-shopt-battery/probes/default-expand_aliases.sh) | [MATCH](c39-shopt-battery/probes/set-expand_aliases.sh) | [MATCH](c39-shopt-battery/probes/unset-expand_aliases.sh) | An alias prints `found` → command lookup fails. |
| `extdebug` | off / off | [MATCH](c39-shopt-battery/probes/default-extdebug.sh) | [MATCH](c39-shopt-battery/probes/set-extdebug.sh) | [MATCH](c39-shopt-battery/probes/unset-extdebug.sh) | `declare -F` includes → omits the source position. |
| `extglob` | off / off | [MATCH](c39-shopt-battery/probes/default-extglob.sh) | [MATCH](c39-shopt-battery/probes/set-extglob.sh) | [MATCH](c39-shopt-battery/probes/unset-extglob.sh) | The variable pattern expands to two filenames → stays literal. |
| `extquote` | on / on | [MATCH](c39-shopt-battery/probes/default-extquote.sh) | [MATCH](c39-shopt-battery/probes/set-extquote.sh) | [MATCH](c39-shopt-battery/probes/unset-extquote.sh) | The parameter default contains a tab → retains the ANSI-C quote text. |
| `failglob` | off / off | [MATCH](c39-shopt-battery/probes/default-failglob.sh) | [MATCH](c39-shopt-battery/probes/set-failglob.sh) | [MATCH](c39-shopt-battery/probes/unset-failglob.sh) | The missing glob raises an error → stays literal. |
| `force_fignore` | on / on | [MATCH](c39-shopt-battery/probes/default-force_fignore.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-force_fignore.sh) [D17](#d17) | [DIFFERENCE](c39-shopt-battery/probes/unset-force_fignore.sh) [D18](#d18) | Bash excludes → completes the only `.bak` candidate. Rubash leaves the prefix. |
| `globasciiranges` | on / on | [MATCH](c39-shopt-battery/probes/default-globasciiranges.sh) | [MATCH](c39-shopt-battery/probes/set-globasciiranges.sh) | [DIFFERENCE](c39-shopt-battery/probes/unset-globasciiranges.sh) [D19](#d19) | Bash rejects → accepts `b` in `[A-C]`. Rubash rejects it in both. |
| `globskipdots` | on / on | [MATCH](c39-shopt-battery/probes/default-globskipdots.sh) | [MATCH](c39-shopt-battery/probes/set-globskipdots.sh) | [MATCH](c39-shopt-battery/probes/unset-globskipdots.sh) | `.*` omits → includes `.` and `..`. |
| `globstar` | off / off | [MATCH](c39-shopt-battery/probes/default-globstar.sh) | [MATCH](c39-shopt-battery/probes/set-globstar.sh) | [MATCH](c39-shopt-battery/probes/unset-globstar.sh) | `tree/**/*.k` returns six → three paths. |
| `gnu_errfmt` | off / off | [MATCH](c39-shopt-battery/probes/default-gnu_errfmt.sh) | [MATCH](c39-shopt-battery/probes/set-gnu_errfmt.sh) | [MATCH](c39-shopt-battery/probes/unset-gnu_errfmt.sh) | Command lookup errors use `case.sh:2` → `case.sh: line 2`. |
| `histappend` | off / off | [MATCH](c39-shopt-battery/probes/default-histappend.sh) | [MATCH](c39-shopt-battery/probes/set-histappend.sh) | [MATCH](c39-shopt-battery/probes/unset-histappend.sh) | With a short history limit, the seeded line survives → disappears. |
| `histreedit` | off / off | [MATCH](c39-shopt-battery/probes/default-histreedit.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-histreedit.sh) [D20](#d20) | [DIFFERENCE](c39-shopt-battery/probes/unset-histreedit.sh) [D21](#d21) | Bash reloads the failed search → starts with an empty line. Rubash shows no reloaded text. |
| `histverify` | off / off | [MATCH](c39-shopt-battery/probes/default-histverify.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-histverify.sh) [D22](#d22) | [MATCH](c39-shopt-battery/probes/unset-histverify.sh) | Bash edits the recalled command → executes it immediately. Rubash runs the suffix alone in both. |
| `hostcomplete` | on / on | [MATCH](c39-shopt-battery/probes/default-hostcomplete.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-hostcomplete.sh) [D23](#d23) | [DIFFERENCE](c39-shopt-battery/probes/unset-hostcomplete.sh) [D24](#d24) | Bash inserts the private hostname → keeps the prefix. Rubash keeps the prefix. |
| `huponexit` | off / off | [MATCH](c39-shopt-battery/probes/default-huponexit.sh) | [MATCH](c39-shopt-battery/probes/set-huponexit.sh) | [MATCH](c39-shopt-battery/probes/unset-huponexit.sh) | The waiting job reports `HUP` → `no HUP` at login-shell exit. |
| `inherit_errexit` | off / off | [MATCH](c39-shopt-battery/probes/default-inherit_errexit.sh) | [MATCH](c39-shopt-battery/probes/set-inherit_errexit.sh) | [MATCH](c39-shopt-battery/probes/unset-inherit_errexit.sh) | The substitution stops at `false` → prints `alive`. |
| `interactive_comments` | on / on | [MATCH](c39-shopt-battery/probes/default-interactive_comments.sh) | [MATCH](c39-shopt-battery/probes/set-interactive_comments.sh) | [DIFFERENCE](c39-shopt-battery/probes/unset-interactive_comments.sh) [D25](#d25) | Bash prints `red` → `red # blue`. Rubash prints `red` twice. |
| `lastpipe` | off / off | [MATCH](c39-shopt-battery/probes/default-lastpipe.sh) | [MATCH](c39-shopt-battery/probes/set-lastpipe.sh) | [MATCH](c39-shopt-battery/probes/unset-lastpipe.sh) | The pipeline leaves the variable `wet` → `dry`. |
| `lithist` | off / off | [MATCH](c39-shopt-battery/probes/default-lithist.sh) | [MATCH](c39-shopt-battery/probes/set-lithist.sh) | [MATCH](c39-shopt-battery/probes/unset-lithist.sh) | The saved loop retains newlines → uses semicolons. |
| `localvar_inherit` | off / off | [MATCH](c39-shopt-battery/probes/default-localvar_inherit.sh) | [MATCH](c39-shopt-battery/probes/set-localvar_inherit.sh) | [MATCH](c39-shopt-battery/probes/unset-localvar_inherit.sh) | A new local reads `seed` → `empty`. |
| `localvar_unset` | off / off | [MATCH](c39-shopt-battery/probes/default-localvar_unset.sh) | [MATCH](c39-shopt-battery/probes/set-localvar_unset.sh) | [MATCH](c39-shopt-battery/probes/unset-localvar_unset.sh) | Unsetting an enclosing local gives `gone` → exposes `outer`. |
| `login_shell` | off / off | [MATCH](c39-shopt-battery/probes/default-login_shell.sh) | [MATCH](c39-shopt-battery/probes/set-login_shell.sh) | [MATCH](c39-shopt-battery/probes/unset-login_shell.sh) | The ordinary shell remains non-login in both queries. |
| `mailwarn` | off / off | [MATCH](c39-shopt-battery/probes/default-mailwarn.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-mailwarn.sh) [D26](#d26) | [MATCH](c39-shopt-battery/probes/unset-mailwarn.sh) | Bash announces mailbox access → stays silent. Rubash stays silent. |
| `no_empty_cmd_completion` | off / off | [MATCH](c39-shopt-battery/probes/default-no_empty_cmd_completion.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-no_empty_cmd_completion.sh) [D27](#d27) | [DIFFERENCE](c39-shopt-battery/probes/unset-no_empty_cmd_completion.sh) [D28](#d28) | Double Tab suppresses → prints the command list. Editor feedback differs. |
| `nocaseglob` | off / off | [MATCH](c39-shopt-battery/probes/default-nocaseglob.sh) | [MATCH](c39-shopt-battery/probes/set-nocaseglob.sh) | [MATCH](c39-shopt-battery/probes/unset-nocaseglob.sh) | An uppercase prefix matches both lowercase files → stays literal. |
| `nocasematch` | off / off | [MATCH](c39-shopt-battery/probes/default-nocasematch.sh) | [MATCH](c39-shopt-battery/probes/set-nocasematch.sh) | [MATCH](c39-shopt-battery/probes/unset-nocasematch.sh) | The mixed-case `case` branch prints `yes` → `no`. |
| `noexpand_translation` | off / off | [MATCH](c39-shopt-battery/probes/default-noexpand_translation.sh) | [DIFFERENCE](c39-shopt-battery/probes/set-noexpand_translation.sh) [D29](#d29) | [DIFFERENCE](c39-shopt-battery/probes/unset-noexpand_translation.sh) [D30](#d30) | Bash prints `$v` → `oak`. Rubash prints `sapling` twice. |
| `nullglob` | off / off | [MATCH](c39-shopt-battery/probes/default-nullglob.sh) | [MATCH](c39-shopt-battery/probes/set-nullglob.sh) | [MATCH](c39-shopt-battery/probes/unset-nullglob.sh) | A missing glob supplies zero → one positional argument. |
| `patsub_replacement` | on / on | [MATCH](c39-shopt-battery/probes/default-patsub_replacement.sh) | [MATCH](c39-shopt-battery/probes/set-patsub_replacement.sh) | [MATCH](c39-shopt-battery/probes/unset-patsub_replacement.sh) | The replacement yields `a[t]om` → `a[&]om`. |
| `progcomp` | on / on | [MATCH](c39-shopt-battery/probes/default-progcomp.sh) | [MATCH](c39-shopt-battery/probes/set-progcomp.sh) | [DIFFERENCE](c39-shopt-battery/probes/unset-progcomp.sh) [D31](#d31) | Tab inserts `glacier` → retains `gl`. Bell feedback differs. |
| `progcomp_alias` | off / off | [MATCH](c39-shopt-battery/probes/default-progcomp_alias.sh) | [MATCH](c39-shopt-battery/probes/set-progcomp_alias.sh) | [DIFFERENCE](c39-shopt-battery/probes/unset-progcomp_alias.sh) [D32](#d32) | Alias completion inserts `glacier` → retains `gl`. Bell feedback differs. |
| `promptvars` | on / on | [MATCH](c39-shopt-battery/probes/default-promptvars.sh) | [MATCH](c39-shopt-battery/probes/set-promptvars.sh) | [MATCH](c39-shopt-battery/probes/unset-promptvars.sh) | Prompt expansion prints `ash` → `$v`. |
| `restricted_shell` | off / off | [MATCH](c39-shopt-battery/probes/default-restricted_shell.sh) | [MATCH](c39-shopt-battery/probes/set-restricted_shell.sh) | [MATCH](c39-shopt-battery/probes/unset-restricted_shell.sh) | An ordinary shell stays unrestricted and `cd` succeeds in both. |
| `shift_verbose` | off / off | [MATCH](c39-shopt-battery/probes/default-shift_verbose.sh) | [MATCH](c39-shopt-battery/probes/set-shift_verbose.sh) | [MATCH](c39-shopt-battery/probes/unset-shift_verbose.sh) | Excessive `shift` diagnoses → stays silent. Both exit 1. |
| `sourcepath` | on / on | [MATCH](c39-shopt-battery/probes/default-sourcepath.sh) | [MATCH](c39-shopt-battery/probes/set-sourcepath.sh) | [MATCH](c39-shopt-battery/probes/unset-sourcepath.sh) | Sourcing by name finds `seed` in PATH → fails. |
| `varredir_close` | off / off | [MATCH](c39-shopt-battery/probes/default-varredir_close.sh) | [MATCH](c39-shopt-battery/probes/set-varredir_close.sh) | [MATCH](c39-shopt-battery/probes/unset-varredir_close.sh) | Descriptor reuse diagnoses a closed fd → writes `ink`. |
| `xpg_echo` | off / off | [MATCH](c39-shopt-battery/probes/default-xpg_echo.sh) | [MATCH](c39-shopt-battery/probes/set-xpg_echo.sh) | [MATCH](c39-shopt-battery/probes/unset-xpg_echo.sh) | Plain `echo` interprets → preserves the tab escape. |

An off option and an invalid name can both give status 1 under `-p`. The separate output streams distinguish them.

## Output forms

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

The first tab in the full listing follows 20 bytes in Rubash and 15 in Bash. The enabled-only reusable listing (`-sp`) matches. With `-q`, the tested enabled pair returned 0 and the mixed group returned 1, both silently. Named `-s` and `-u` mutations produced no output even with `-p` in the tested combinations.

| Probe | Operation | Exit R / B | Verdict |
|---|---|---|---|
| [form-all](c39-shopt-battery/probes/form-all.sh) | `shopt` | 0 / 0 | DIFFERENCE [D36](#d36) |
| [form-reusable](c39-shopt-battery/probes/form-reusable.sh) | `shopt -p` | 0 / 0 | DIFFERENCE [D37](#d37) |
| [form-enabled](c39-shopt-battery/probes/form-enabled.sh) | `shopt -s` | 0 / 0 | DIFFERENCE [D38](#d38) |
| [form-disabled](c39-shopt-battery/probes/form-disabled.sh) | `shopt -u` | 0 / 0 | DIFFERENCE [D39](#d39) |
| [form-enabled-reusable](c39-shopt-battery/probes/form-enabled-reusable.sh) | `shopt -sp` | 0 / 0 | MATCH |
| [form-disabled-reusable](c39-shopt-battery/probes/form-disabled-reusable.sh) | `shopt -pu` | 0 / 0 | DIFFERENCE [D40](#d40) |
| [form-quiet](c39-shopt-battery/probes/form-quiet.sh) | `shopt -q` | 0 / 0 | MATCH |
| [form-quiet-on](c39-shopt-battery/probes/form-quiet-on.sh) | `shopt -q cmdhist extquote` | 0 / 0 | MATCH |
| [form-quiet-off](c39-shopt-battery/probes/form-quiet-off.sh) | `shopt -q dotglob` | 1 / 1 | MATCH |
| [form-quiet-mixed](c39-shopt-battery/probes/form-quiet-mixed.sh) | `shopt -q extquote dotglob cmdhist` | 1 / 1 | MATCH |
| [form-quiet-print](c39-shopt-battery/probes/form-quiet-print.sh) | `shopt -qp extquote dotglob` | 1 / 1 | MATCH |
| [form-names](c39-shopt-battery/probes/form-names.sh) | `shopt dotglob cmdhist dotglob` | 1 / 1 | DIFFERENCE [D41](#d41) |
| [form-reordered](c39-shopt-battery/probes/form-reordered.sh) | `shopt -p xpg_echo cmdhist dotglob` | 1 / 1 | MATCH |
| [form-enable](c39-shopt-battery/probes/form-enable.sh) | `shopt -s dotglob nullglob` | 0 / 0 | MATCH |
| [form-disable](c39-shopt-battery/probes/form-disable.sh) | `shopt -u extquote cmdhist` | 0 / 0 | MATCH |
| [form-print-set](c39-shopt-battery/probes/form-print-set.sh) | `shopt -p -s nullglob` | 0 / 0 | MATCH |
| [form-print-unset](c39-shopt-battery/probes/form-print-unset.sh) | `shopt -up extquote` | 0 / 0 | MATCH |
| [form-delimiter](c39-shopt-battery/probes/form-delimiter.sh) | `shopt -p -- extglob` | 1 / 1 | MATCH |
| [form-shell](c39-shopt-battery/probes/form-shell.sh) | `shopt -o pipefail nounset` | 1 / 1 | DIFFERENCE [D42](#d42) |
| [form-shell-print](c39-shopt-battery/probes/form-shell-print.sh) | `shopt -op errexit braceexpand` | 1 / 1 | MATCH |
| [form-shell-quiet](c39-shopt-battery/probes/form-shell-quiet.sh) | `shopt -oq braceexpand` | 0 / 0 | MATCH |
| [form-dash](c39-shopt-battery/probes/form-dash.sh) | `shopt -` | 1 / 1 | MATCH |
| [form-restore](c39-shopt-battery/probes/form-restore.sh) | Replay a captured unset state | 1 / 1 | MATCH |
| [form-shell-toggle](c39-shopt-battery/probes/form-shell-toggle.sh) | Change pipeline status via the -o namespace | 0 / 0 | MATCH |
| [form-scope](c39-shopt-battery/probes/form-scope.sh) | Observe option state across a subshell boundary | 0 / 0 | MATCH |
| [form-compat-switch](c39-shopt-battery/probes/form-compat-switch.sh) | Set two compatibility levels in sequence | 0 / 0 | MATCH |
| [form-alias](c39-shopt-battery/probes/form-alias.sh) | Check if the two expansion names share a switch | 0 / 1 | DIFFERENCE [D43](#d43) |
| [form-mirror](c39-shopt-battery/probes/form-mirror.sh) | Inspect the options mirror before and after an unset | 0 / 0 | MATCH |
| [form-quiet-set](c39-shopt-battery/probes/form-quiet-set.sh) | Examine mutation with quiet mode | 0 / 0 | MATCH |
| [form-quiet-unset](c39-shopt-battery/probes/form-quiet-unset.sh) | Examine clearing with quiet mode | 1 / 1 | MATCH |

## Invalid arguments

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

All diagnostic streams here match byte for byte. The single DIFFERENCE comes from the stdout padding for a valid operand after `+s`. Unknown flags such as `-z` emitted usage and exited 2. Unknown names such as `drizzle` exited 1 even under `-q`. In `invalid-mixed`, the final print showed that both valid neighbors were enabled despite the diagnostic.

The following stderr captures were identical in both shells. The full streams for every case are in [results.json](c39-shopt-battery/results.json).

```json
{
  "invalid-query": "case.sh: line 1: shopt: drizzle: invalid shell option name\n",
  "invalid-cluster": "case.sh: line 1: shopt: -z: invalid option\nshopt: usage: shopt [-pqsu] [-o] [optname ...]\n",
  "invalid-both": "case.sh: line 1: shopt: cannot set and unset shell options simultaneously\n",
  "invalid-shell-name": "case.sh: line 1: shopt: dotglob: invalid option name\n",
  "invalid-multi": "case.sh: line 1: shopt: drizzle: invalid shell option name\ncase.sh: line 1: shopt: bogus: invalid shell option name\n"
}
```

| Probe | Operation | Exit R / B | Verdict |
|---|---|---|---|
| [invalid-unknown](c39-shopt-battery/probes/invalid-unknown.sh) | `shopt drizzle` | 1 / 1 | MATCH |
| [invalid-query](c39-shopt-battery/probes/invalid-query.sh) | `shopt -q drizzle` | 1 / 1 | MATCH |
| [invalid-print](c39-shopt-battery/probes/invalid-print.sh) | `shopt -p drizzle` | 1 / 1 | MATCH |
| [invalid-set](c39-shopt-battery/probes/invalid-set.sh) | `shopt -s drizzle` | 1 / 1 | MATCH |
| [invalid-unset](c39-shopt-battery/probes/invalid-unset.sh) | `shopt -u drizzle` | 1 / 1 | MATCH |
| [invalid-case](c39-shopt-battery/probes/invalid-case.sh) | `shopt -s DotGlob` | 1 / 1 | MATCH |
| [invalid-empty](c39-shopt-battery/probes/invalid-empty.sh) | `shopt -p ''` | 1 / 1 | MATCH |
| [invalid-end](c39-shopt-battery/probes/invalid-end.sh) | `shopt -- -x` | 1 / 1 | MATCH |
| [invalid-dash](c39-shopt-battery/probes/invalid-dash.sh) | `shopt -z` | 2 / 2 | MATCH |
| [invalid-cluster](c39-shopt-battery/probes/invalid-cluster.sh) | `shopt -sqz` | 2 / 2 | MATCH |
| [invalid-conflict](c39-shopt-battery/probes/invalid-conflict.sh) | `shopt -su dotglob` | 1 / 1 | MATCH |
| [invalid-both](c39-shopt-battery/probes/invalid-both.sh) | `shopt -s -u` | 1 / 1 | MATCH |
| [invalid-shell-name](c39-shopt-battery/probes/invalid-shell-name.sh) | `shopt -o dotglob` | 1 / 1 | MATCH |
| [invalid-wrong-namespace](c39-shopt-battery/probes/invalid-wrong-namespace.sh) | `shopt pipefail` | 1 / 1 | MATCH |
| [invalid-multi](c39-shopt-battery/probes/invalid-multi.sh) | `shopt -p drizzle cmdhist bogus` | 1 / 1 | MATCH |
| [invalid-leading-valid](c39-shopt-battery/probes/invalid-leading-valid.sh) | `shopt -q dotglob drizzle` | 1 / 1 | MATCH |
| [invalid-mixed](c39-shopt-battery/probes/invalid-mixed.sh) | `shopt -s dotglob drizzle extglob` then `shopt -p dotglob extglob` | 0 / 0 | MATCH |
| [invalid-long](c39-shopt-battery/probes/invalid-long.sh) | `shopt --bogus` | 2 / 2 | MATCH |
| [invalid-plus](c39-shopt-battery/probes/invalid-plus.sh) | `shopt +s dotglob` | 1 / 1 | DIFFERENCE [D44](#d44) |

## Interactions

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

The three digits encode `extglob`, `failglob` and `nullglob` in that order. Each script explicitly sets or clears all three. An unquoted variable supplies `words/@(tin|tan)` (hit) or `words/@(oak|fir)` (miss), avoiding a parse-time parenthesis error. The hit names exist even when extended matching is disabled.

Each result pair reads R / B. “Literal” keeps the pattern between the sentinels, “drop” leaves only `L R`, “expand” yields `L words/tan words/tin R`, and “error” gives an empty stdout, a no-match diagnostic and status 1.

| E F N | Hit R / B | Hit verdict | Miss R / B | Miss verdict |
|---|---|---|---|---|
| `000` | literal / literal | [MATCH](c39-shopt-battery/probes/cube-000-hit.sh) | literal / literal | [MATCH](c39-shopt-battery/probes/cube-000-miss.sh) |
| `001` | literal / drop | [DIFFERENCE](c39-shopt-battery/probes/cube-001-hit.sh) [D45](#d45) | literal / drop | [DIFFERENCE](c39-shopt-battery/probes/cube-001-miss.sh) [D46](#d46) |
| `010` | literal / error | [DIFFERENCE](c39-shopt-battery/probes/cube-010-hit.sh) [D47](#d47) | literal / error | [DIFFERENCE](c39-shopt-battery/probes/cube-010-miss.sh) [D48](#d48) |
| `011` | literal / error | [DIFFERENCE](c39-shopt-battery/probes/cube-011-hit.sh) [D49](#d49) | literal / error | [DIFFERENCE](c39-shopt-battery/probes/cube-011-miss.sh) [D50](#d50) |
| `100` | expand / expand | [MATCH](c39-shopt-battery/probes/cube-100-hit.sh) | literal / literal | [MATCH](c39-shopt-battery/probes/cube-100-miss.sh) |
| `101` | expand / expand | [MATCH](c39-shopt-battery/probes/cube-101-hit.sh) | drop / drop | [MATCH](c39-shopt-battery/probes/cube-101-miss.sh) |
| `110` | expand / expand | [MATCH](c39-shopt-battery/probes/cube-110-hit.sh) | error / error | [MATCH](c39-shopt-battery/probes/cube-110-miss.sh) |
| `111` | expand / expand | [MATCH](c39-shopt-battery/probes/cube-111-hit.sh) | error / error | [MATCH](c39-shopt-battery/probes/cube-111-miss.sh) |

With extended matching enabled, the two shells agree on all hit and miss cases. On a miss with both failure and removal requested, the expansion error wins. With extended matching disabled, the disagreement occurs when either failure or removal is requested.

## Globstar depth

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

The fixture places `root.k` at depth zero, `one.k` at one, `two.k` at two and `three.k` at three. It also has a second branch, hidden paths, an empty directory and `tree/jump → a`. The counts below come from splitting the captured, space-separated `echo` output. No fixture name in this table contains whitespace. Both shells exited 0 throughout this table.

| Probe | Pattern | Additional flag | Words R / B | Verdict |
|---|---|---|---|---|
| [depth-all](c39-shopt-battery/probes/depth-all.sh) | `tree/**` | — | 13 / 13 | MATCH |
| [depth-dirs](c39-shopt-battery/probes/depth-dirs.sh) | `tree/**/` | — | 7 / 7 | MATCH |
| [depth-zero](c39-shopt-battery/probes/depth-zero.sh) | `tree/**/root.k` | — | 1 / 1 | MATCH |
| [depth-one](c39-shopt-battery/probes/depth-one.sh) | `tree/**/one.k` | — | 2 / 2 | MATCH |
| [depth-two](c39-shopt-battery/probes/depth-two.sh) | `tree/**/two.k` | — | 1 / 1 | MATCH |
| [depth-three](c39-shopt-battery/probes/depth-three.sh) | `tree/**/three.k` | — | 1 / 1 | MATCH |
| [depth-repeated](c39-shopt-battery/probes/depth-repeated.sh) | `tree/**/**/*.k` | — | 6 / 6 | MATCH |
| [depth-bounded](c39-shopt-battery/probes/depth-bounded.sh) | `tree/*/**/*.k` | — | 4 / 7 | DIFFERENCE [D51](#d51) |
| [depth-mid](c39-shopt-battery/probes/depth-mid.sh) | `tree/**/b/*.k` | — | 2 / 2 | MATCH |
| [depth-hidden](c39-shopt-battery/probes/depth-hidden.sh) | `tree/**/*.k` | dotglob | 10 / 10 | MATCH |
| [depth-leaf](c39-shopt-battery/probes/depth-leaf.sh) | `tree/**/c/**` | — | 2 / 2 | MATCH |
| [depth-link](c39-shopt-battery/probes/depth-link.sh) | `tree/jump/**/*.k` | — | 3 / 3 | MATCH |
| [depth-absent](c39-shopt-battery/probes/depth-absent.sh) | `tree/**/none` | nullglob | 0 / 0 | MATCH |
| [depth-dotdirs](c39-shopt-battery/probes/depth-dotdirs.sh) | `tree/**/` | dotglob | 9 / 9 | MATCH |
| [depth-ends](c39-shopt-battery/probes/depth-ends.sh) | `tree/**/b/**/` | — | 4 / 4 | MATCH |
| [depth-suffix](c39-shopt-battery/probes/depth-suffix.sh) | `tree/**.k` | — | 1 / 1 | MATCH |

The four depth-specific tests match. The explicit symlink prefix `tree/jump/**/*.k` also matches. For `tree/*/**/*.k`, Bash additionally prints `jump` paths to `one.k`, `two.k` and `three.k`. The byte captures preserve their exact order.

## Additional controls

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

The startup checks launch with `--login` or `-r`. Both shells kept the corresponding flag on after the clear request. The array controls exercise an escaped dollar, and the history controls inject an entry after clearing the list.

| Probe | Operation | Exit R / B | Verdict |
|---|---|---|---|
| [edge-escaped-s](c39-shopt-battery/probes/edge-escaped-s.sh) | Inspect an escaped dollar in an associative arithmetic subscript | 0 / 0 | DIFFERENCE [D33](#d33) |
| [edge-history-s](c39-shopt-battery/probes/edge-history-s.sh) | Inspect history after clearing and then injecting an entry | 0 / 0 | MATCH |
| [edge-escaped-u](c39-shopt-battery/probes/edge-escaped-u.sh) | Inspect an escaped dollar in an associative arithmetic subscript | 0 / 0 | DIFFERENCE [D34](#d34) |
| [edge-history-u](c39-shopt-battery/probes/edge-history-u.sh) | Inspect history after clearing and then injecting an entry | 0 / 0 | DIFFERENCE [D35](#d35) |
| [edge-login](c39-shopt-battery/probes/edge-login.sh) | Try to clear the login flag in a login shell | 0 / 0 | MATCH |
| [edge-restricted](c39-shopt-battery/probes/edge-restricted.sh) | Try to clear restricted mode before cd | 1 / 1 | MATCH |

## Replay

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

Rubash came from [main at 305f14c0d](https://github.com/unixwin/rubash/commit/305f14c0d43e6380fdd6825da6b3515f0367f0a2). The locked debug build reported `GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)` and `build: 305f14c0d (debug)`. The comparator was `/usr/bin/bash`. All scripts were written for C39 without importing a published test corpus.

| Executable measured | SHA-256 |
|---|---|
| `target/debug/rubash` | `41aa6cede8e5f1223aa1a0d9d9c79a5080039105efb7c1921d3c9622ea2a2cfe` |
| `/usr/bin/bash` | `223fe8564b60636bc738b6178d3ba9a50ef7d791266b0efae6363bb716e4c47f` |

From the checkout root on this Linux environment, run the following to repeat the comparisons. Python 3.11 or newer, PTYs, `/proc/self/cwd` and the installed US English locales are used. A rebuilt binary can have a different build ID after report commits.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --locked --bin rubash
D=cloud-reports/c39-shopt-battery
python3 "$D/replay.py" > target/c39-replay.json
cmp "$D/results.json" target/c39-replay.json
python3 "$D/replay.py" cube-011-hit set-histverify depth-bounded
```

- [Original scripts](c39-shopt-battery/probes) and [case manifest](c39-shopt-battery/cases.json) define the whole input, including any keys entered after sourcing a script. Each file is LF-terminated. Each trial gets a new process and fresh fixture directory.
- [Replay runner and fixture definitions](c39-shopt-battery/replay.py) use `argv[0]=shell` and `--noprofile --norc` for both binaries. The environment starts with `LC_ALL=C`, `PATH=/usr/bin:/bin`, a private HOME, `TERM=dumb`, empty PS1 and PS2, and HISTFILE and INPUTRC set to `/dev/null`. The collation and translation probes select their own locale. The translation fixture maps `sapling` to `$v`.
- 224 ordinary file probes use `case.sh` and null stdin. 32 prompt probes use `-i` with a controlling PTY, source `. case.sh`, send the manifest’s keys and append `exit` plus LF. This includes 2 login-shell probes. The editor’s writes to stderr are captured, including BEL, carriage returns, redraws and echoed input.
- 2 window probes direct stderr to a dedicated 23-row, 92-column PTY with output processing off. 4 history-file probes start a nested interactive copy of the same binary via `./shell`. The remaining file probes use `--login` or `-r`. The waiting job in the HUP tests signals readiness before exit. The checkjobs scripts suppress only the launch PID at its source.
- The runner compares the original byte strings and return codes before encoding. No sorting, path masking, prompt stripping, newline conversion or merging of streams occurs. A timeout or signal aborts the run. Both complete runs finished and `cmp` found their result files identical.
- [Recorded results](c39-shopt-battery/results.json) contain every original, reduction and isolated control. [Reduced inputs](c39-shopt-battery/reductions.json) are keyed by the original probe ID. Replay accepts any selection of IDs. The 51 reductions and 7 extra editor controls are excluded from the 264 original verdicts.

## Dossiers

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED**

Each entry links the original and identifies the fields that differed. I removed setup commands, redundant option requests, operands and pattern components, then reran each smaller case. The target was the same observable discrepancy. For example, a different parser error after dropping an array declaration would not reproduce a changed key. I kept the invocation itself when its output form was under test. These are the smallest scripts I found for each operation with the fixed fixtures. Shorter equivalent programs may exist.

Fenced shell scripts show the contents of `case.sh`, including a final LF. For the interactive mode, the listed keys are a JSON string sent after sourcing that file and before the runner’s automatic `exit\n`. If only keys remain, the runner skips the source command. Window and history modes use the terminal setup described above. All reduced pairs below still yielded DIFFERENCE.

Each capture is JSON. Decode a stream as a JSON string and encode the resulting characters as Latin-1 to recover the exact bytes. For example, `""` is empty, `"\n"` is one LF, `"\u0007"` is BEL and `"\t"` is a tab. Spaces inside quotes are significant. When the two runs have identical captures for a shell pair, one block covers both.

<a id="d01"></a>

### D01 · `default-array_expand_once`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/default-array_expand_once.sh) · DIFFERENCE in **stdout, stderr** · mode `file`

Both queries exit 1. Rubash prints an off state while Bash diagnoses the name.

**Original and minimized script**

```bash
shopt -p array_expand_once
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "shopt -u array_expand_once\n", "stderr": "", "status": 1},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: array_expand_once: invalid shell option name\n", "status": 1}
}
```

<a id="d02"></a>

### D02 · `set-array_expand_once`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-array_expand_once.sh) · DIFFERENCE in **stdout, stderr** · mode `file`

The setter alone isolates option recognition. The enabled Rubash run also retains the keyed element.

**Minimized script**

```bash
shopt -s array_expand_once
```

**Original captures**

```json
{
  "rubash": {"stdout": "declare -A bins=([red]=\"5\" )\n", "stderr": "", "status": 0},
  "bash": {"stdout": "declare -A bins=()\n", "stderr": "case.sh: line 1: shopt: array_expand_once: invalid shell option name\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: array_expand_once: invalid shell option name\n", "status": 1}
}
```

<a id="d03"></a>

### D03 · `unset-array_expand_once`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-array_expand_once.sh) · DIFFERENCE in **stderr** · mode `file`

Only Bash diagnoses the unset request. The following operation masks its status.

**Minimized script**

```bash
shopt -u array_expand_once
```

**Original captures**

```json
{
  "rubash": {"stdout": "declare -A bins=()\n", "stderr": "", "status": 0},
  "bash": {"stdout": "declare -A bins=()\n", "stderr": "case.sh: line 1: shopt: array_expand_once: invalid shell option name\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: array_expand_once: invalid shell option name\n", "status": 1}
}
```

<a id="d04"></a>

### D04 · `default-bash_source_fullpath`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/default-bash_source_fullpath.sh) · DIFFERENCE in **stdout, stderr** · mode `file`

Both queries exit 1. Rubash prints an off state while Bash diagnoses the name.

**Original and minimized script**

```bash
shopt -p bash_source_fullpath
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "shopt -u bash_source_fullpath\n", "stderr": "", "status": 1},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: bash_source_fullpath: invalid shell option name\n", "status": 1}
}
```

<a id="d05"></a>

### D05 · `set-bash_source_fullpath`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-bash_source_fullpath.sh) · DIFFERENCE in **stdout, stderr** · mode `file`

The setter alone isolates option recognition. The enabled Rubash run also reports an absolute source name.

**Minimized script**

```bash
shopt -s bash_source_fullpath
```

**Original captures**

```json
{
  "rubash": {"stdout": "absolute\n", "stderr": "", "status": 0},
  "bash": {"stdout": "relative\n", "stderr": "case.sh: line 1: shopt: bash_source_fullpath: invalid shell option name\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: bash_source_fullpath: invalid shell option name\n", "status": 1}
}
```

<a id="d06"></a>

### D06 · `unset-bash_source_fullpath`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-bash_source_fullpath.sh) · DIFFERENCE in **stderr** · mode `file`

Only Bash diagnoses the unset request. The following operation masks its status.

**Minimized script**

```bash
shopt -u bash_source_fullpath
```

**Original captures**

```json
{
  "rubash": {"stdout": "relative\n", "stderr": "", "status": 0},
  "bash": {"stdout": "relative\n", "stderr": "case.sh: line 1: shopt: bash_source_fullpath: invalid shell option name\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 1: shopt: bash_source_fullpath: invalid shell option name\n", "status": 1}
}
```

<a id="d07"></a>

### D07 · `set-cdspell`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-cdspell.sh) · DIFFERENCE in **stdout, stderr, status** · mode `interactive`

Bash changes to sky and prints the correction. Rubash reports a missing directory. A single missing letter also triggers it.

Original prompt input was `"cd syk\n"`.

**Minimized script**

```bash
shopt -s cdspell
```

**Reduced prompt input** `"cd sk\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\ncd syk\nshell: cd: syk: No such file or directory\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "sky\n", "stderr": ". case.sh\ncd syk\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\ncd sk\nshell: cd: sk: No such file or directory\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "sky\n", "stderr": ". case.sh\ncd sk\nexit\nexit\n", "status": 0}
}
```

<a id="d08"></a>

### D08 · `unset-checkhash`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-checkhash.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

Bash attempts the stale absolute path. Rubash runs the named command. The default off state suffices.

**Minimized script**

```bash
hash -p /x uname
uname
```

**Original captures**

```json
{
  "rubash": {"stdout": "b\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 3: /proc/self/cwd/gone: No such file or directory\n", "status": 127}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "Linux\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: /x: No such file or directory\n", "status": 127}
}
```

<a id="d09"></a>

### D09 · `set-checkjobs`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-checkjobs.sh) · DIFFERENCE in **stdout** · mode `interactive`

Both defer exit and report the running job. The spacing after Running differs. The redirection keeps the launch PID out of the observation.

Original prompt input was `"exit\n"`.

**Minimized script**

```bash
shopt -s checkjobs
{ sleep .4& } 2>z
```

**Reduced prompt input** `"exit\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "[1]+  Running                    sleep 0.4 &\n", "stderr": ". case.sh\nexit\nexit\nThere are running jobs.\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "[1]+  Running                 sleep 0.4 &\n", "stderr": ". case.sh\nexit\nexit\nThere are running jobs.\nexit\nexit\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "[1]+  Running                    sleep .4 &\n", "stderr": ". case.sh\nexit\nexit\nThere are running jobs.\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "[1]+  Running                 sleep .4 &\n", "stderr": ". case.sh\nexit\nexit\nThere are running jobs.\nexit\nexit\n", "status": 1}
}
```

<a id="d10"></a>

### D10 · `set-checkwinsize`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-checkwinsize.sh) · DIFFERENCE in **stdout** · mode `window`

After an external command Bash reads the terminal dimensions. Rubash retains the stale values. One initially unset dimension suffices with the default enabled.

**Minimized script**

```bash
/bin/true
echo $LINES
```

**Original captures**

```json
{
  "rubash": {"stdout": "3 7\n", "stderr": "", "status": 0},
  "bash": {"stdout": "23 92\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "\n", "stderr": "", "status": 0},
  "bash": {"stdout": "23\n", "stderr": "", "status": 0}
}
```

<a id="d11"></a>

### D11 · `set-complete_fullquote`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-complete_fullquote.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Only Bash completes through the directory variable. The dollar in the inserted name then undergoes expansion. The default on state suffices.

Original prompt input was `"echo $D/te\t\nshopt -p complete_fullquote\n"`.

**Minimized script**

```bash
D=sky
```

**Reduced prompt input** `"echo $D/t\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "sky/te\nshopt -s complete_fullquote\n", "stderr": ". case.sh\necho $D/te\nshopt -p complete_fullquote\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/test\nshopt -s complete_fullquote\n", "stderr": ". case.sh\necho $D/test$coin \nshopt -p complete_fullquote\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "sky/t\n", "stderr": ". case.sh\necho $D/t\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/test\n", "stderr": ". case.sh\necho $D/test$coin \nexit\nexit\n", "status": 0}
}
```

<a id="d12"></a>

### D12 · `unset-complete_fullquote`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-complete_fullquote.sh) · DIFFERENCE in **stdout, stderr, status** · mode `interactive`

Only Bash completes the word. The following query also finds the flag back on in Bash and still off in Rubash.

Original prompt input was `"echo $D/te\t\nshopt -p complete_fullquote\n"`.

**Minimized script**

```bash
shopt -u complete_fullquote
D=sky
```

**Reduced prompt input** `"echo $D/t\t\nshopt -q complete_fullquote\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "sky/te\nshopt -u complete_fullquote\n", "stderr": ". case.sh\necho $D/te\nshopt -p complete_fullquote\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "sky/test\nshopt -s complete_fullquote\n", "stderr": ". case.sh\necho $D/test$coin \nshopt -p complete_fullquote\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "sky/t\n", "stderr": ". case.sh\necho $D/t\nshopt -q complete_fullquote\nexit\nexit\n", "status": 1},
  "bash": {"stdout": "sky/test\n", "stderr": ". case.sh\necho $D/test$coin \nshopt -q complete_fullquote\nexit\nexit\n", "status": 0}
}
```

<a id="d13"></a>

### D13 · `set-direxpand`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-direxpand.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Bash rewrites the variable reference to its path and completes the filename. Rubash retains the partial input.

Original prompt input was `"echo $D/do\t\n"`.

**Minimized script**

```bash
shopt -s direxpand
D=/proc/self/cwd/sky
```

**Reduced prompt input** `"echo $D/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/sky/do\n", "stderr": ". case.sh\necho $D/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/sky/down.bak\n", "stderr": ". case.sh\necho $D/do\b\b\b\b\b/proc/self/cwd/sky/down.bak \nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/sky/d\n", "stderr": ". case.sh\necho $D/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/sky/down.bak\n", "stderr": ". case.sh\necho $D/d\b\b\b\b/proc/self/cwd/sky/down.bak \nexit\nexit\n", "status": 0}
}
```

<a id="d14"></a>

### D14 · `unset-direxpand`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-direxpand.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Bash retains the variable reference while completing the name. Rubash leaves the prefix alone. This is also visible with the default off state.

Original prompt input was `"echo $D/do\t\n"`.

**Minimized script**

```bash
D=sky
```

**Reduced prompt input** `"echo $D/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/sky/do\n", "stderr": ". case.sh\necho $D/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/sky/down.bak\n", "stderr": ". case.sh\necho $D/down.bak \nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "sky/d\n", "stderr": ". case.sh\necho $D/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/down.bak\n", "stderr": ". case.sh\necho $D/down.bak \nexit\nexit\n", "status": 0}
}
```

<a id="d15"></a>

### D15 · `set-dirspell`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-dirspell.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Bash corrects the directory and completes the filename. Rubash echoes the original partial path.

Original prompt input was `"echo /proc/self/cwd/syk/do\t\n"`.

**Minimized script**

```bash
shopt -s dirspell direxpand
```

**Reduced prompt input** `"echo /proc/self/cwd/sk/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/syk/do\n", "stderr": ". case.sh\necho /proc/self/cwd/syk/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/sky/down.bak\n", "stderr": ". case.sh\necho /proc/self/cwd/syk/do\b\b\b\b\bky/down.bak \nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/sk/d\n", "stderr": ". case.sh\necho /proc/self/cwd/sk/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/sky/down.bak\n", "stderr": ". case.sh\necho /proc/self/cwd/sk/d\b\by/down.bak \nexit\nexit\n", "status": 0}
}
```

<a id="d16"></a>

### D16 · `unset-dirspell`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-dirspell.sh) · DIFFERENCE in **stderr** · mode `interactive`

Neither completes the misspelled path. Only Bash emits BEL. The default spelling setting and a shorter relative path suffice.

Original prompt input was `"echo /proc/self/cwd/syk/do\t\n"`.

**Minimized prompt-only script** `": sk/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "/proc/self/cwd/syk/do\n", "stderr": ". case.sh\necho /proc/self/cwd/syk/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "/proc/self/cwd/syk/do\n", "stderr": ". case.sh\necho /proc/self/cwd/syk/do\u0007\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ": sk/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ": sk/d\u0007\nexit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d17"></a>

### D17 · `set-force_fignore`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-force_fignore.sh) · DIFFERENCE in **stderr** · mode `interactive`

Both leave the ignored candidate incomplete. Only Bash emits BEL. The default on state suffices.

Original prompt input was `"echo sky/do\t\n"`.

**Minimized script**

```bash
FIGNORE=.bak
```

**Reduced prompt input** `": sky/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "sky/do\n", "stderr": ". case.sh\necho sky/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/do\n", "stderr": ". case.sh\necho sky/do\u0007\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n: sky/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n: sky/d\u0007\nexit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d18"></a>

### D18 · `unset-force_fignore`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-force_fignore.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Only Bash supplies the sole candidate with an ignored suffix.

Original prompt input was `"echo sky/do\t\n"`.

**Minimized script**

```bash
shopt -u force_fignore
FIGNORE=.bak
```

**Reduced prompt input** `"echo sky/d\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "sky/do\n", "stderr": ". case.sh\necho sky/do\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/down.bak\n", "stderr": ". case.sh\necho sky/down.bak \nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "sky/d\n", "stderr": ". case.sh\necho sky/d\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "sky/down.bak\n", "stderr": ". case.sh\necho sky/down.bak \nexit\nexit\n", "status": 0}
}
```

<a id="d19"></a>

### D19 · `unset-globasciiranges`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-globasciiranges.sh) · DIFFERENCE in **status** · mode `file`

Only Bash accepts b in the range under this locale. The streams are empty. The result is entirely in the exit status.

**Minimized script**

```bash
shopt -u globasciiranges
LC_ALL=en_US
[[ b = [A-C] ]]
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "", "status": 1},
  "bash": {"stdout": "", "stderr": "", "status": 0}
}
```

<a id="d20"></a>

### D20 · `set-histreedit`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-histreedit.sh) · DIFFERENCE in **stderr** · mode `interactive`

Bash redraws the failed history substitution before Ctrl-U erases it. Rubash goes directly to the next input.

Original prompt input was `"!missing\n\u0015:\n"`.

**Minimized script**

```bash
shopt -s histreedit
```

**Reduced prompt input** `"!x\n\u0015"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n!missing\nshell: !missing: event not found\n:\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n!missing\nshell: !missing: event not found\n!missing\r        \r:\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n!x\nshell: !x: event not found\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n!x\nshell: !x: event not found\n!x\r  \rexit\nexit\n", "status": 0}
}
```

<a id="d21"></a>

### D21 · `unset-histreedit`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-histreedit.sh) · DIFFERENCE in **stderr** · mode `interactive`

After the failed search, Ctrl-U at an empty prompt emits BEL only in Bash. The default off state suffices.

Original prompt input was `"!missing\n\u0015:\n"`.

**Minimized prompt-only script** `"!x\n\u0015"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n!missing\nshell: !missing: event not found\n:\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n!missing\nshell: !missing: event not found\n\u0007:\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": "!x\nshell: !x: event not found\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "!x\nshell: !x: event not found\n\u0007exit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\u0015"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d22"></a>

### D22 · `set-histverify`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-histverify.sh) · DIFFERENCE in **stdout, stderr, status** · mode `interactive`

Bash appends the next input to the recalled echo. Rubash attempts the suffix as a separate command.

Original prompt input was `"echo elm\n!!\ns\n"`.

**Minimized script**

```bash
shopt -s histverify
```

**Reduced prompt input** `"echo\n!!\n x\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "elm\n", "stderr": ". case.sh\necho elm\n!!\ns\nshell: s: command not found\nexit\nexit\n", "status": 127},
  "bash": {"stdout": "elm\nelms\n", "stderr": ". case.sh\necho elm\n!!\necho elms\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "\n", "stderr": ". case.sh\necho\n!!\n x\nshell: x: command not found\nexit\nexit\n", "status": 127},
  "bash": {"stdout": "\nx\n", "stderr": ". case.sh\necho\n!!\necho x\nexit\nexit\n", "status": 0}
}
```

<a id="d23"></a>

### D23 · `set-hostcomplete`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-hostcomplete.sh) · DIFFERENCE in **stdout, stderr** · mode `interactive`

Only Bash inserts the hostname supplied by the fixture. The default on state suffices.

Original prompt input was `"echo @birch\t\n"`.

**Minimized script**

```bash
HOSTFILE=hosts
```

**Reduced prompt input** `"echo @b\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "@birch\n", "stderr": ". case.sh\necho @birch\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "@birchgrove\n", "stderr": ". case.sh\necho @birchgrove \nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@b\n", "stderr": ". case.sh\necho @b\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "@birchgrove\n", "stderr": ". case.sh\necho @birchgrove \nexit\nexit\n", "status": 0}
}
```

<a id="d24"></a>

### D24 · `unset-hostcomplete`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-hostcomplete.sh) · DIFFERENCE in **stderr** · mode `interactive`

Neither shell completes the hostname. Only Bash emits BEL.

Original prompt input was `"echo @birch\t\n"`.

**Minimized script**

```bash
shopt -u hostcomplete
```

**Reduced prompt input** `": @b\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "@birch\n", "stderr": ". case.sh\necho @birch\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "@birch\n", "stderr": ". case.sh\necho @birch\u0007\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n: @b\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n: @b\u0007\nexit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d25"></a>

### D25 · `unset-interactive_comments`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-interactive_comments.sh) · DIFFERENCE in **stdout** · mode `interactive`

Bash includes the hash in the arguments. Rubash still drops the comment.

Original prompt input was `"echo red # blue\n"`.

**Minimized script**

```bash
shopt -u interactive_comments
```

**Reduced prompt input** `"echo #\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "red\n", "stderr": ". case.sh\necho red # blue\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "red # blue\n", "stderr": ". case.sh\necho red # blue\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "\n", "stderr": ". case.sh\necho #\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "#\n", "stderr": ". case.sh\necho #\nexit\nexit\n", "status": 0}
}
```

<a id="d26"></a>

### D26 · `set-mailwarn`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-mailwarn.sh) · DIFFERENCE in **stdout** · mode `interactive`

Only Bash announces a read after the mailbox access time advances.

Original prompt input was `"touch -a -d 2040-01-01 box\n"`.

**Minimized script**

```bash
shopt -s mailwarn
MAILCHECK=0 MAIL=/proc/self/cwd/box
```

**Reduced prompt input** `"touch -ad tomorrow box\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\ntouch -a -d 2040-01-01 box\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "The mail in /proc/self/cwd/box has been read\n", "stderr": ". case.sh\ntouch -a -d 2040-01-01 box\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\ntouch -ad tomorrow box\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "The mail in /proc/self/cwd/box has been read\n", "stderr": ". case.sh\ntouch -ad tomorrow box\nexit\nexit\n", "status": 0}
}
```

<a id="d27"></a>

### D27 · `set-no_empty_cmd_completion`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-no_empty_cmd_completion.sh) · DIFFERENCE in **stderr** · mode `interactive`

Both suppress the list on double Tab. Only Bash emits BEL.

Original prompt input was `"\t\t:\n"`.

**Minimized script**

```bash
shopt -s no_empty_cmd_completion
```

**Reduced prompt input** `"\t\t"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n:\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n\u0007\u0007:\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n\u0007\u0007exit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d28"></a>

### D28 · `unset-no_empty_cmd_completion`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-no_empty_cmd_completion.sh) · DIFFERENCE in **stderr** · mode `interactive`

Both render a command list. BEL, the first dot entry and trailing spaces differ. The default off state suffices.

Original prompt input was `"\t\t:\n"`.

**Minimized script**

```bash
PATH=sky
```

**Reduced prompt input** `"\t\t"`

**Original captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n\n!          caller     disown     export     if         pwd        test       unset\n.          case       do         false      in         read       then       until\n:          cd         done       fc         jobs       readarray  time       wait\n[          command    echo       fg         kill       readonly   times      while\n[[         compgen    elif       fi         let        return     trap       {\n]]         complete   else       for        local      select     true       }\nalias      compopt    enable     function   logout     set        type\nbg         continue   esac       getopts    mapfile    shift      typeset\nbind       coproc     eval       hash       popd       shopt      ulimit\nbreak      declare    exec       help       printf     source     umask\nbuiltin    dirs       exit       history    pushd      suspend    unalias\n:\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n\u0007\n!          caller     disown     export     if         pwd        test       unset\n./         case       do         false      in         read       then       until\n:          cd         done       fc         jobs       readarray  time       wait\n[          command    echo       fg         kill       readonly   times      while\n[[         compgen    elif       fi         let        return     trap       {\n]]         complete   else       for        local      select     true       }\nalias      compopt    enable     function   logout     set        type       \nbg         continue   esac       getopts    mapfile    shift      typeset    \nbind       coproc     eval       hash       popd       shopt      ulimit     \nbreak      declare    exec       help       printf     source     umask      \nbuiltin    dirs       exit       history    pushd      suspend    unalias    \n:\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n\n!          caller     disown     export     if         pwd        test       unset\n.          case       do         false      in         read       then       until\n:          cd         done       fc         jobs       readarray  time       wait\n[          command    echo       fg         kill       readonly   times      while\n[[         compgen    elif       fi         let        return     trap       {\n]]         complete   else       for        local      select     true       }\nalias      compopt    enable     function   logout     set        type\nbg         continue   esac       getopts    mapfile    shift      typeset\nbind       coproc     eval       hash       popd       shopt      ulimit\nbreak      declare    exec       help       printf     source     umask\nbuiltin    dirs       exit       history    pushd      suspend    unalias\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n\u0007\n!          caller     disown     export     if         pwd        test       unset\n./         case       do         false      in         read       then       until\n:          cd         done       fc         jobs       readarray  time       wait\n[          command    echo       fg         kill       readonly   times      while\n[[         compgen    elif       fi         let        return     trap       {\n]]         complete   else       for        local      select     true       }\nalias      compopt    enable     function   logout     set        type       \nbg         continue   esac       getopts    mapfile    shift      typeset    \nbind       coproc     eval       hash       popd       shopt      ulimit     \nbreak      declare    exec       help       printf     source     umask      \nbuiltin    dirs       exit       history    pushd      suspend    unalias    \nexit\nexit\n", "status": 0}
}
```

<a id="d29"></a>

### D29 · `set-noexpand_translation`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/set-noexpand_translation.sh) · DIFFERENCE in **stdout** · mode `file`

Bash prints the translated parameter reference literally. Rubash prints the untranslated message ID.

**Minimized script**

```bash
shopt -s noexpand_translation
LC_ALL=en_US TEXTDOMAIN=grove TEXTDOMAINDIR=messages
echo $"sapling"
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "sapling\n", "stderr": "", "status": 0},
  "bash": {"stdout": "$v\n", "stderr": "", "status": 0}
}
```

<a id="d30"></a>

### D30 · `unset-noexpand_translation`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-noexpand_translation.sh) · DIFFERENCE in **stdout** · mode `file`

Bash expands the translated parameter reference. The unset variable in the reduction expands to empty. Rubash prints the untranslated message ID.

**Minimized script**

```bash
LC_ALL=en_US TEXTDOMAIN=grove TEXTDOMAINDIR=messages
echo $"sapling"
```

**Original captures**

```json
{
  "rubash": {"stdout": "sapling\n", "stderr": "", "status": 0},
  "bash": {"stdout": "oak\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "sapling\n", "stderr": "", "status": 0},
  "bash": {"stdout": "\n", "stderr": "", "status": 0}
}
```

<a id="d31"></a>

### D31 · `unset-progcomp`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-progcomp.sh) · DIFFERENCE in **stderr** · mode `interactive`

Neither inserts the registered word while programmable completion is disabled. Only Bash emits BEL.

Original prompt input was `"echo gl\t\n"`.

**Minimized script**

```bash
shopt -u progcomp
complete -W ga :
```

**Reduced prompt input** `": g\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "gl\n", "stderr": ". case.sh\necho gl\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "gl\n", "stderr": ". case.sh\necho gl\u0007\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\n: g\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\n: g\u0007\nexit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d32"></a>

### D32 · `unset-progcomp_alias`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/unset-progcomp_alias.sh) · DIFFERENCE in **stderr** · mode `interactive`

Neither follows the alias to the registered word with the flag off. Only Bash emits BEL. The default off state suffices.

Original prompt input was `"e gl\t\n"`.

**Minimized script**

```bash
alias e=:
complete -W ga :
```

**Reduced prompt input** `"e g\t\n"`

**Original captures**

```json
{
  "rubash": {"stdout": "gl\n", "stderr": ". case.sh\ne gl\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "gl\n", "stderr": ". case.sh\ne gl\u0007\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "", "stderr": ". case.sh\ne g\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": ". case.sh\ne g\u0007\nexit\nexit\n", "status": 0}
}
```

**Single-key minimum for the bell alone**

With no setup file, send `"\t"` before the automatic exit. This isolates the editor feedback from the option behavior.

```json
{
  "rubash": {"stdout": "", "stderr": "exit\nexit\n", "status": 0},
  "bash": {"stdout": "", "stderr": "\u0007exit\nexit\n", "status": 0}
}
```

<a id="d33"></a>

### D33 · `edge-escaped-s`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/edge-escaped-s.sh) · DIFFERENCE in **stdout** · mode `file`

Bash retains the dollar and key name. Rubash retains a backslash and uses the expanded value. The split persists with the option at default and the key variable unset.

**Minimized script**

```bash
declare -A a
((a[\$k]++))
echo ${!a[@]}
```

**Original captures**

```json
{
  "rubash": {"stdout": "declare -A jar=([\"\\\\plum\"]=\"1\" )\n", "stderr": "", "status": 0},
  "bash": {"stdout": "declare -A jar=([\"\\$key\"]=\"1\" )\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "\\\n", "stderr": "", "status": 0},
  "bash": {"stdout": "$k\n", "stderr": "", "status": 0}
}
```

<a id="d34"></a>

### D34 · `edge-escaped-u`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/edge-escaped-u.sh) · DIFFERENCE in **stdout** · mode `file`

Bash retains the dollar and key name. Rubash retains a backslash and uses the expanded value. The split persists with the option at default and the key variable unset.

**Minimized script**

```bash
declare -A a
((a[\$k]++))
echo ${!a[@]}
```

**Original captures**

```json
{
  "rubash": {"stdout": "declare -A jar=([\"\\\\plum\"]=\"1\" )\n", "stderr": "", "status": 0},
  "bash": {"stdout": "declare -A jar=([\"\\$key\"]=\"1\" )\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "\\\n", "stderr": "", "status": 0},
  "bash": {"stdout": "$k\n", "stderr": "", "status": 0}
}
```

<a id="d35"></a>

### D35 · `edge-history-u`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/edge-history-u.sh) · DIFFERENCE in **stdout** · mode `history`

After clearing and inserting history, only Bash retains the preexisting entry. The default off state and end of input suffice.

**Minimized script**

```bash
PS1= HISTFILE=book ./shell -i <<E
history -c
history -s a
E
cat book
```

**Original captures**

```json
{
  "rubash": {"stdout": "amber\nexit\n", "stderr": "shopt -u histappend\nhistory -c\nhistory -s amber\nexit\nexit\n", "status": 0},
  "bash": {"stdout": "before\namber\nexit\n", "stderr": "shopt -u histappend\nhistory -c\nhistory -s amber\nexit\nexit\n", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "a\n", "stderr": "history -c\nhistory -s a\nexit\n", "status": 0},
  "bash": {"stdout": "before\na\n", "stderr": "history -c\nhistory -s a\nexit\n", "status": 0}
}
```

<a id="d36"></a>

### D36 · `form-all`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-all.sh) · DIFFERENCE in **stdout** · mode `file`

The complete listings differ in name set, ordering and padding before the tab.

**Original and minimized script**

```bash
shopt
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "array_expand_once   \toff\nassoc_expand_once   \toff\nautocd              \toff\nbash_source_fullpath\toff\ncdable_vars         \toff\ncdspell             \toff\ncheckhash           \toff\ncheckjobs           \toff\ncheckwinsize        \ton\ncmdhist             \ton\ncompat31            \toff\ncompat32            \toff\ncompat40            \toff\ncompat41            \toff\ncompat42            \toff\ncompat43            \toff\ncompat44            \toff\ncomplete_fullquote  \ton\ndirexpand           \toff\ndirspell            \toff\ndotglob             \toff\nexecfail            \toff\nexpand_aliases      \toff\nextdebug            \toff\nextglob             \toff\nextquote            \ton\nfailglob            \toff\nforce_fignore       \ton\nglobasciiranges     \ton\nglobskipdots        \ton\nglobstar            \toff\ngnu_errfmt          \toff\nhistappend          \toff\nhistreedit          \toff\nhistverify          \toff\nhostcomplete        \ton\nhuponexit           \toff\ninherit_errexit     \toff\ninteractive_comments\ton\nlastpipe            \toff\nlithist             \toff\nlocalvar_inherit    \toff\nlocalvar_unset      \toff\nlogin_shell         \toff\nmailwarn            \toff\nno_empty_cmd_completion\toff\nnocaseglob          \toff\nnocasematch         \toff\nnoexpand_translation\toff\nnullglob            \toff\npatsub_replacement  \ton\nprogcomp            \ton\nprogcomp_alias      \toff\npromptvars          \ton\nrestricted_shell    \toff\nshift_verbose       \toff\nsourcepath          \ton\nvarredir_close      \toff\nxpg_echo            \toff\n", "stderr": "", "status": 0},
  "bash": {"stdout": "autocd         \toff\nassoc_expand_once\toff\ncdable_vars    \toff\ncdspell        \toff\ncheckhash      \toff\ncheckjobs      \toff\ncheckwinsize   \ton\ncmdhist        \ton\ncompat31       \toff\ncompat32       \toff\ncompat40       \toff\ncompat41       \toff\ncompat42       \toff\ncompat43       \toff\ncompat44       \toff\ncomplete_fullquote\ton\ndirexpand      \toff\ndirspell       \toff\ndotglob        \toff\nexecfail       \toff\nexpand_aliases \toff\nextdebug       \toff\nextglob        \toff\nextquote       \ton\nfailglob       \toff\nforce_fignore  \ton\nglobasciiranges\ton\nglobskipdots   \ton\nglobstar       \toff\ngnu_errfmt     \toff\nhistappend     \toff\nhistreedit     \toff\nhistverify     \toff\nhostcomplete   \ton\nhuponexit      \toff\ninherit_errexit\toff\ninteractive_comments\ton\nlastpipe       \toff\nlithist        \toff\nlocalvar_inherit\toff\nlocalvar_unset \toff\nlogin_shell    \toff\nmailwarn       \toff\nno_empty_cmd_completion\toff\nnocaseglob     \toff\nnocasematch    \toff\nnoexpand_translation\toff\nnullglob       \toff\npatsub_replacement\ton\nprogcomp       \ton\nprogcomp_alias \toff\npromptvars     \ton\nrestricted_shell\toff\nshift_verbose  \toff\nsourcepath     \ton\nvarredir_close \toff\nxpg_echo       \toff\n", "stderr": "", "status": 0}
}
```

<a id="d37"></a>

### D37 · `form-reusable`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-reusable.sh) · DIFFERENCE in **stdout** · mode `file`

The reusable listings differ in name set and ordering.

**Original and minimized script**

```bash
shopt -p
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "shopt -u array_expand_once\nshopt -u assoc_expand_once\nshopt -u autocd\nshopt -u bash_source_fullpath\nshopt -u cdable_vars\nshopt -u cdspell\nshopt -u checkhash\nshopt -u checkjobs\nshopt -s checkwinsize\nshopt -s cmdhist\nshopt -u compat31\nshopt -u compat32\nshopt -u compat40\nshopt -u compat41\nshopt -u compat42\nshopt -u compat43\nshopt -u compat44\nshopt -s complete_fullquote\nshopt -u direxpand\nshopt -u dirspell\nshopt -u dotglob\nshopt -u execfail\nshopt -u expand_aliases\nshopt -u extdebug\nshopt -u extglob\nshopt -s extquote\nshopt -u failglob\nshopt -s force_fignore\nshopt -s globasciiranges\nshopt -s globskipdots\nshopt -u globstar\nshopt -u gnu_errfmt\nshopt -u histappend\nshopt -u histreedit\nshopt -u histverify\nshopt -s hostcomplete\nshopt -u huponexit\nshopt -u inherit_errexit\nshopt -s interactive_comments\nshopt -u lastpipe\nshopt -u lithist\nshopt -u localvar_inherit\nshopt -u localvar_unset\nshopt -u login_shell\nshopt -u mailwarn\nshopt -u no_empty_cmd_completion\nshopt -u nocaseglob\nshopt -u nocasematch\nshopt -u noexpand_translation\nshopt -u nullglob\nshopt -s patsub_replacement\nshopt -s progcomp\nshopt -u progcomp_alias\nshopt -s promptvars\nshopt -u restricted_shell\nshopt -u shift_verbose\nshopt -s sourcepath\nshopt -u varredir_close\nshopt -u xpg_echo\n", "stderr": "", "status": 0},
  "bash": {"stdout": "shopt -u autocd\nshopt -u assoc_expand_once\nshopt -u cdable_vars\nshopt -u cdspell\nshopt -u checkhash\nshopt -u checkjobs\nshopt -s checkwinsize\nshopt -s cmdhist\nshopt -u compat31\nshopt -u compat32\nshopt -u compat40\nshopt -u compat41\nshopt -u compat42\nshopt -u compat43\nshopt -u compat44\nshopt -s complete_fullquote\nshopt -u direxpand\nshopt -u dirspell\nshopt -u dotglob\nshopt -u execfail\nshopt -u expand_aliases\nshopt -u extdebug\nshopt -u extglob\nshopt -s extquote\nshopt -u failglob\nshopt -s force_fignore\nshopt -s globasciiranges\nshopt -s globskipdots\nshopt -u globstar\nshopt -u gnu_errfmt\nshopt -u histappend\nshopt -u histreedit\nshopt -u histverify\nshopt -s hostcomplete\nshopt -u huponexit\nshopt -u inherit_errexit\nshopt -s interactive_comments\nshopt -u lastpipe\nshopt -u lithist\nshopt -u localvar_inherit\nshopt -u localvar_unset\nshopt -u login_shell\nshopt -u mailwarn\nshopt -u no_empty_cmd_completion\nshopt -u nocaseglob\nshopt -u nocasematch\nshopt -u noexpand_translation\nshopt -u nullglob\nshopt -s patsub_replacement\nshopt -s progcomp\nshopt -u progcomp_alias\nshopt -s promptvars\nshopt -u restricted_shell\nshopt -u shift_verbose\nshopt -s sourcepath\nshopt -u varredir_close\nshopt -u xpg_echo\n", "stderr": "", "status": 0}
}
```

<a id="d38"></a>

### D38 · `form-enabled`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-enabled.sh) · DIFFERENCE in **stdout** · mode `file`

The enabled names agree. The padding before the tab differs.

**Original and minimized script**

```bash
shopt -s
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "checkwinsize        \ton\ncmdhist             \ton\ncomplete_fullquote  \ton\nextquote            \ton\nforce_fignore       \ton\nglobasciiranges     \ton\nglobskipdots        \ton\nhostcomplete        \ton\ninteractive_comments\ton\npatsub_replacement  \ton\nprogcomp            \ton\npromptvars          \ton\nsourcepath          \ton\n", "stderr": "", "status": 0},
  "bash": {"stdout": "checkwinsize   \ton\ncmdhist        \ton\ncomplete_fullquote\ton\nextquote       \ton\nforce_fignore  \ton\nglobasciiranges\ton\nglobskipdots   \ton\nhostcomplete   \ton\ninteractive_comments\ton\npatsub_replacement\ton\nprogcomp       \ton\npromptvars     \ton\nsourcepath     \ton\n", "stderr": "", "status": 0}
}
```

<a id="d39"></a>

### D39 · `form-disabled`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-disabled.sh) · DIFFERENCE in **stdout** · mode `file`

The disabled listings differ in name set, ordering and padding.

**Original and minimized script**

```bash
shopt -u
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "array_expand_once   \toff\nassoc_expand_once   \toff\nautocd              \toff\nbash_source_fullpath\toff\ncdable_vars         \toff\ncdspell             \toff\ncheckhash           \toff\ncheckjobs           \toff\ncompat31            \toff\ncompat32            \toff\ncompat40            \toff\ncompat41            \toff\ncompat42            \toff\ncompat43            \toff\ncompat44            \toff\ndirexpand           \toff\ndirspell            \toff\ndotglob             \toff\nexecfail            \toff\nexpand_aliases      \toff\nextdebug            \toff\nextglob             \toff\nfailglob            \toff\nglobstar            \toff\ngnu_errfmt          \toff\nhistappend          \toff\nhistreedit          \toff\nhistverify          \toff\nhuponexit           \toff\ninherit_errexit     \toff\nlastpipe            \toff\nlithist             \toff\nlocalvar_inherit    \toff\nlocalvar_unset      \toff\nlogin_shell         \toff\nmailwarn            \toff\nno_empty_cmd_completion\toff\nnocaseglob          \toff\nnocasematch         \toff\nnoexpand_translation\toff\nnullglob            \toff\nprogcomp_alias      \toff\nrestricted_shell    \toff\nshift_verbose       \toff\nvarredir_close      \toff\nxpg_echo            \toff\n", "stderr": "", "status": 0},
  "bash": {"stdout": "autocd         \toff\nassoc_expand_once\toff\ncdable_vars    \toff\ncdspell        \toff\ncheckhash      \toff\ncheckjobs      \toff\ncompat31       \toff\ncompat32       \toff\ncompat40       \toff\ncompat41       \toff\ncompat42       \toff\ncompat43       \toff\ncompat44       \toff\ndirexpand      \toff\ndirspell       \toff\ndotglob        \toff\nexecfail       \toff\nexpand_aliases \toff\nextdebug       \toff\nextglob        \toff\nfailglob       \toff\nglobstar       \toff\ngnu_errfmt     \toff\nhistappend     \toff\nhistreedit     \toff\nhistverify     \toff\nhuponexit      \toff\ninherit_errexit\toff\nlastpipe       \toff\nlithist        \toff\nlocalvar_inherit\toff\nlocalvar_unset \toff\nlogin_shell    \toff\nmailwarn       \toff\nno_empty_cmd_completion\toff\nnocaseglob     \toff\nnocasematch    \toff\nnoexpand_translation\toff\nnullglob       \toff\nprogcomp_alias \toff\nrestricted_shell\toff\nshift_verbose  \toff\nvarredir_close \toff\nxpg_echo       \toff\n", "stderr": "", "status": 0}
}
```

<a id="d40"></a>

### D40 · `form-disabled-reusable`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-disabled-reusable.sh) · DIFFERENCE in **stdout** · mode `file`

The unset commands differ in name set and ordering.

**Original and minimized script**

```bash
shopt -pu
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "shopt -u array_expand_once\nshopt -u assoc_expand_once\nshopt -u autocd\nshopt -u bash_source_fullpath\nshopt -u cdable_vars\nshopt -u cdspell\nshopt -u checkhash\nshopt -u checkjobs\nshopt -u compat31\nshopt -u compat32\nshopt -u compat40\nshopt -u compat41\nshopt -u compat42\nshopt -u compat43\nshopt -u compat44\nshopt -u direxpand\nshopt -u dirspell\nshopt -u dotglob\nshopt -u execfail\nshopt -u expand_aliases\nshopt -u extdebug\nshopt -u extglob\nshopt -u failglob\nshopt -u globstar\nshopt -u gnu_errfmt\nshopt -u histappend\nshopt -u histreedit\nshopt -u histverify\nshopt -u huponexit\nshopt -u inherit_errexit\nshopt -u lastpipe\nshopt -u lithist\nshopt -u localvar_inherit\nshopt -u localvar_unset\nshopt -u login_shell\nshopt -u mailwarn\nshopt -u no_empty_cmd_completion\nshopt -u nocaseglob\nshopt -u nocasematch\nshopt -u noexpand_translation\nshopt -u nullglob\nshopt -u progcomp_alias\nshopt -u restricted_shell\nshopt -u shift_verbose\nshopt -u varredir_close\nshopt -u xpg_echo\n", "stderr": "", "status": 0},
  "bash": {"stdout": "shopt -u autocd\nshopt -u assoc_expand_once\nshopt -u cdable_vars\nshopt -u cdspell\nshopt -u checkhash\nshopt -u checkjobs\nshopt -u compat31\nshopt -u compat32\nshopt -u compat40\nshopt -u compat41\nshopt -u compat42\nshopt -u compat43\nshopt -u compat44\nshopt -u direxpand\nshopt -u dirspell\nshopt -u dotglob\nshopt -u execfail\nshopt -u expand_aliases\nshopt -u extdebug\nshopt -u extglob\nshopt -u failglob\nshopt -u globstar\nshopt -u gnu_errfmt\nshopt -u histappend\nshopt -u histreedit\nshopt -u histverify\nshopt -u huponexit\nshopt -u inherit_errexit\nshopt -u lastpipe\nshopt -u lithist\nshopt -u localvar_inherit\nshopt -u localvar_unset\nshopt -u login_shell\nshopt -u mailwarn\nshopt -u no_empty_cmd_completion\nshopt -u nocaseglob\nshopt -u nocasematch\nshopt -u noexpand_translation\nshopt -u nullglob\nshopt -u progcomp_alias\nshopt -u restricted_shell\nshopt -u shift_verbose\nshopt -u varredir_close\nshopt -u xpg_echo\n", "stderr": "", "status": 0}
}
```

<a id="d41"></a>

### D41 · `form-names`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-names.sh) · DIFFERENCE in **stdout** · mode `file`

One named row already exposes the difference in column padding.

**Minimized script**

```bash
shopt dotglob
```

**Original captures**

```json
{
  "rubash": {"stdout": "dotglob             \toff\ncmdhist             \ton\ndotglob             \toff\n", "stderr": "", "status": 1},
  "bash": {"stdout": "dotglob        \toff\ncmdhist        \ton\ndotglob        \toff\n", "stderr": "", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "dotglob             \toff\n", "stderr": "", "status": 1},
  "bash": {"stdout": "dotglob        \toff\n", "stderr": "", "status": 1}
}
```

<a id="d42"></a>

### D42 · `form-shell`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-shell.sh) · DIFFERENCE in **stdout** · mode `file`

One row in the set -o namespace exposes the same padding difference.

**Minimized script**

```bash
shopt -o nounset
```

**Original captures**

```json
{
  "rubash": {"stdout": "pipefail            \toff\nnounset             \toff\n", "stderr": "", "status": 1},
  "bash": {"stdout": "pipefail       \toff\nnounset        \toff\n", "stderr": "", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "nounset             \toff\n", "stderr": "", "status": 1},
  "bash": {"stdout": "nounset        \toff\n", "stderr": "", "status": 1}
}
```

<a id="d43"></a>

### D43 · `form-alias`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/form-alias.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

Rubash shows the other spelling as enabled. Bash rejects that name. The second query operand is unnecessary.

**Minimized script**

```bash
shopt -s assoc_expand_once
shopt -p array_expand_once
```

**Original captures**

```json
{
  "rubash": {"stdout": "shopt -s array_expand_once\nshopt -s assoc_expand_once\n", "stderr": "", "status": 0},
  "bash": {"stdout": "shopt -s assoc_expand_once\n", "stderr": "case.sh: line 2: shopt: array_expand_once: invalid shell option name\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "shopt -s array_expand_once\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: shopt: array_expand_once: invalid shell option name\n", "status": 1}
}
```

<a id="d44"></a>

### D44 · `invalid-plus`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/invalid-plus.sh) · DIFFERENCE in **stdout** · mode `file`

Both treat +s as an invalid name and continue. The difference is in the valid row’s padding. Removing that row loses the difference.

**Original and minimized script**

```bash
shopt +s dotglob
```

**Original and minimized captures**

```json
{
  "rubash": {"stdout": "dotglob             \toff\n", "stderr": "case.sh: line 1: shopt: +s: invalid shell option name\n", "status": 1},
  "bash": {"stdout": "dotglob        \toff\n", "stderr": "case.sh: line 1: shopt: +s: invalid shell option name\n", "status": 1}
}
```

<a id="d45"></a>

### D45 · `cube-001-hit`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-001-hit.sh) · DIFFERENCE in **stdout** · mode `file`

With extglob off, Bash drops the word while Rubash prints the pattern literally.

**Minimized script**

```bash
shopt -s nullglob
echo ${a-@(bin)}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(tin|tan) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "L R\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@(bin)\n", "stderr": "", "status": 0},
  "bash": {"stdout": "\n", "stderr": "", "status": 0}
}
```

<a id="d46"></a>

### D46 · `cube-001-miss`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-001-miss.sh) · DIFFERENCE in **stdout** · mode `file`

With extglob off, Bash drops the word while Rubash prints the pattern literally.

**Minimized script**

```bash
shopt -s nullglob
echo ${a-@()}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(oak|fir) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "L R\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@()\n", "stderr": "", "status": 0},
  "bash": {"stdout": "\n", "stderr": "", "status": 0}
}
```

<a id="d47"></a>

### D47 · `cube-010-hit`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-010-hit.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

With extglob off, Bash rejects the expansion while Rubash prints the pattern literally.

**Minimized script**

```bash
shopt -s failglob
echo ${a-@(bin)}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(tin|tan) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 5: no match: words/@(tin|tan)\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@(bin)\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: no match: @(bin)\n", "status": 1}
}
```

<a id="d48"></a>

### D48 · `cube-010-miss`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-010-miss.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

With extglob off, Bash rejects the expansion while Rubash prints the pattern literally.

**Minimized script**

```bash
shopt -s failglob
echo ${a-@()}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(oak|fir) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 5: no match: words/@(oak|fir)\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@()\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: no match: @()\n", "status": 1}
}
```

<a id="d49"></a>

### D49 · `cube-011-hit`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-011-hit.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

With extglob off, Bash rejects the expansion while Rubash prints the pattern literally. The failure also occurs without nullglob.

**Minimized script**

```bash
shopt -s failglob
echo ${a-@(bin)}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(tin|tan) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 5: no match: words/@(tin|tan)\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@(bin)\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: no match: @(bin)\n", "status": 1}
}
```

<a id="d50"></a>

### D50 · `cube-011-miss`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/cube-011-miss.sh) · DIFFERENCE in **stdout, stderr, status** · mode `file`

With extglob off, Bash rejects the expansion while Rubash prints the pattern literally. The failure also occurs without nullglob.

**Minimized script**

```bash
shopt -s failglob
echo ${a-@()}
```

**Original captures**

```json
{
  "rubash": {"stdout": "L words/@(oak|fir) R\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 5: no match: words/@(oak|fir)\n", "status": 1}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "@()\n", "stderr": "", "status": 0},
  "bash": {"stdout": "", "stderr": "case.sh: line 2: no match: @()\n", "status": 1}
}
```

<a id="d51"></a>

### D51 · `depth-bounded`

GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) UNCALIBRATED

[Original script](c39-shopt-battery/probes/depth-bounded.sh) · DIFFERENCE in **stdout** · mode `file`

Bash descends through the wildcard-selected jump symlink. Rubash omits those paths. Isolating that branch leaves the literal pattern in Rubash.

**Minimized script**

```bash
shopt -s globstar
echo */j*/**
```

**Original captures**

```json
{
  "rubash": {"stdout": "tree/a/b/c/three.k tree/a/b/two.k tree/a/one.k tree/z/other.k\n", "stderr": "", "status": 0},
  "bash": {"stdout": "tree/a/b/c/three.k tree/a/b/two.k tree/a/one.k tree/jump/b/c/three.k tree/jump/b/two.k tree/jump/one.k tree/z/other.k\n", "stderr": "", "status": 0}
}
```

**Minimized captures**

```json
{
  "rubash": {"stdout": "*/j*/**\n", "stderr": "", "status": 0},
  "bash": {"stdout": "tree/jump tree/jump/b tree/jump/b/c tree/jump/b/c/three.k tree/jump/b/two.k tree/jump/one.k\n", "stderr": "", "status": 0}
}
```
