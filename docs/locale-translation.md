# `$"..."` locale translation (rubash#3261)

GNU bash translates a `$"msgid"` string through gettext; rubash returned the
msgid in every locale until rubash#3261. This note records the contract, the
catalog search on Windows and Unix, and the remaining gaps. Owners:
`src/gettext.rs` (catalogs, lookup, token rewrite) and
`src/executor/locale_translation.rs` (when a string is translated).

## GNU contract

| Step | GNU source | Rubash owner |
|---|---|---|
| Recognize `$"..."` at word level / inside `${...}` | `parse.y:5548-5613 read_token_word`, `parse.y:4096-4125 parse_matched_pair` | `gettext::rewrite_locale_strings` |
| Decide whether to translate | `locale.c:427 localetrans` (LC_MESSAGES chain via `locale.c:345 get_locale_var`; TEXTDOMAIN) | `Executor::live_translation_context`, `gettext::TranslationContext::new` |
| Look the msgid up | glibc `dcigettext.c` DCIGETTEXT / `_nl_find_domain` / `_nl_explode_name` / `_nl_make_l10nflist` | `TranslationContext::translate`, `gettext::locale_variants`, `gettext::Catalog` |
| Re-quote the result into the token | `sh_mkdoublequoted(.., 0)`; `sh_single_quote` / `sh_backslash_quote_for_double_quotes` under `shopt -s noexpand_translation` | `LocaleScan::requote` |
| `-D` / `--dump-strings` / `--dump-po-strings` | `shell.c:506-510`, `locale.c:550-565` | `locale::collect_locale_strings` (rubash#1977, unchanged) |

A translation is spliced into the word as `"msgstr"` with nothing escaped, so
it is expanded like any double-quoted text (`$name` in a translation expands,
and a `"` inside a translation toggles quoting exactly as in GNU). With
`noexpand_translation`, a translation that differs from its msgid is
single-quoted instead (inside a double-quoted `${...}` word it is
backslash-quoted for double quotes, except in a `${p/pat/rep}` replacement).

## When a string is translated

GNU translates while the READER builds the word, so the state that counts is
the one in effect when the command was read. These cases were probed from
script files on WSL GNU Bash 5.3.20:

* A whole source line is read before any of it runs. `TEXTDOMAIN=d; echo
  $"m"` prints the msgid, and the next line's `echo $"m"` prints the
  translation. `unset TEXTDOMAIN; echo $"m"` still translates.
* A function body is translated when the DEFINITION is read. A function
  defined before TEXTDOMAIN is set keeps printing msgids.
* `eval` strings and sourced files are read one command at a time.
* `$(...)` and backquote bodies, for/select lists, case subjects and patterns,
  `local`/`declare` operands, pipelines and compound array assignments all
  translate.

Rubash lexes a script or `-c` string up front, where the lexer cooks
`$"msgid"` exactly like `"msgid"` (the C-locale result). The executor
re-derives a word holding a locale string at its expansion funnels:
`expand_command_word` (every simple-command word path), the two
assignment-RHS sites, for/select list words, and the case subject and
patterns. It rewrites the token the way GNU's reader does and cooks the
rewritten token through `lexer::word_value_from_raw`, composed with the
rubash#353/#2772 read-time pins. The read-time state comes from:

* the reader's top list: the state recorded when the command's source line is
  first reached (`line_translation_contexts`, same discipline as
  `line_lex_locales`);
* an eval'd string's or sourced file's own list: the live state when each
  command starts;
* a function call: the state recorded with the definition
  (`FunctionDefinitionLocation::read_translation`);
* anything else, such as host API entry points: the live state.

## Which state translates

* The LC_MESSAGES chain is LC_ALL > LC_MESSAGES > LANG, read from shell
  variables, exported or not. An empty chain, `C`, `POSIX`, or glibc's
  `C.<codeset>` family never translates.
* On Unix the locale must be one the C library can activate. GNU's setlocale
  fails for an uninstalled locale, which leaves LC_MESSAGES on C. Windows has
  no locale archive, so every name is accepted there, consistent with
  `crate::locale`.
* TEXTDOMAIN must be non-empty.
* LANGUAGE is read from the environment the process started with. glibc
  reads it with its own `getenv`, so in-script assignments, exports and
  unsets are invisible. A child process sees what its parent exported.
  LANGUAGE is ignored when the locale is C-family. A `C`/`POSIX` entry in the
  list ends the search.

## Where catalogs are found

For each priority-list entry, the name is exploded like glibc. For example,
`de_DE.UTF-8` gives `de_DE.UTF-8`, `de_DE.utf8`, `de_DE`, `de.UTF-8`,
`de.utf8`, `de`. Every existing `<dir>/<variant>/LC_MESSAGES/<domain>.mo` is
then searched for the msgid in that order. The directory is:

* TEXTDOMAINDIR when set. It is resolved like any shell path
  (`resolve_shell_path`, so `/c/...`, `/mnt/c/...` and `C:\...` all work on
  Windows), and a relative value is resolved against the shell's current
  directory.
* Otherwise the C library default: `/usr/share/locale` on Unix. Windows has
  no system catalog tree, so rubash uses the relocatable-libintl convention
  `<prefix>/share/locale`, where `<prefix>` is the parent of the directory
  holding `rubash.exe`. When the host configured a shell root, the root's
  `/usr/share/locale` is searched first.

The catalog reader is pure Rust, with no libintl dependency. It handles both
byte orders and major revisions 0 and 1. A plural entry answers with
`msgstr[0]`, and a context entry never matches a plain msgid. Catalogs are
cached for the process lifetime, negative results included, as glibc's loaded
domains are.

## Known gaps

* GNU also translates `$"..."` in arithmetic text, array subscripts,
  here-strings, redirection words and `[[ ... ]]` operands. Rubash keeps the
  msgid there.
* A compound array list (`a=(...)`, `a+=(...)`, `declare -a`/`local -a`
  operands, associative `([k]=...)` lists) is translated when the parser
  stored the list text verbatim behind its compound marker, which is the
  case for every shape probed. A list the parser rebuilt through its
  element collector re-quotes cooked values. That loses the `$"`, so such a
  list keeps the msgid rather than risk a reshaped value.
* The msgid is the raw source text between the quotes. GNU's msgid contains
  the REPRINTED form of a nested `$(...)` (normalized spacing, and nested
  `$"..."` rewritten). This is the same residual `--dump-strings` documents.
* Catalog strings are converted only from UTF-8 and ISO-8859-1. glibc
  converts any charset to the locale's codeset.
* glibc keeps a domain bound to the last TEXTDOMAINDIR after
  `unset TEXTDOMAINDIR`, and its translation cache can answer a relative
  TEXTDOMAINDIR after `cd`. Rubash looks in the default directory and
  re-resolves against the current directory instead.
* `locale.alias` names (for example `german`) are not expanded.
* A function's read-time state is recorded per definition execution. A
  function exported to a child process, or re-created from a respawn
  prelude, takes the child's live state.
* `declare -f` still prints a function body's `$"msgid"` where GNU prints
  the rewritten `"msgid"`/`"msgstr"` token (probe 05). The same difference
  exists in the C locale; the function's output itself matches.
