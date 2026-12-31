//! `globstar` (`**`) recursive pathname expansion.

use super::*;

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn globstar_expand<S: BuildHasher>(
    word: &str,
    nullglob: bool,
    failglob: bool,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
) -> PathnameExpansion {
    let parts: Vec<&str> = word.split("**").collect();
    // GNU collapses adjacent ** segments (**/** == **, a/**/** == a/**):
    // probe-verified on WSL GNU 5.2.21 (**/** lists every path exactly once,
    // identical to **). Rebuild the collapsed word and re-enter so those
    // forms reuse the tested single-** path. Only words keeping two or more
    // NON-adjacent ** segments (e.g. **/a/**) reach the multi walk below,
    // plus multi-segment remainders (**/foo*/*) and trailing-slash pattern
    // remainders (**/foo*/).
    if parts.len() > 2 {
        return expand_multi_globstar(
            word,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            env_vars,
            cwd,
        );
    }
    let prefix = parts[0];
    // rubash#1466: the single-** walk below treats the prefix as a
    // LITERAL directory (`sub/**/*.txt`). A prefix carrying a pattern
    // segment (`*/**/*.txt`) must be matched segment-by-segment first —
    // the multi walk's collector is segment-driven and handles a `**`
    // segment at any position, so delegate those words to it. Literal
    // prefixes (``, `/`, `./`, `sub/`) stay on the single path.
    if prefix.split('/').any(|segment| {
        !segment.is_empty() && unquoted_glob_pattern_p(segment, shopt_enabled(env_vars, "extglob"))
    }) {
        return expand_multi_globstar(
            word,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            env_vars,
            cwd,
        );
    }
    // GNU globstar forms (parse.y/glob.c GLOBSTAR): a bare `**` matches every
    // file and directory at any depth (empty remainder), `**/` matches
    // directories only with a trailing slash in the output, and `**/pattern`
    // applies the pattern at every depth. Symlinked directories are listed as
    // entries but never recursed into (loop avoidance).
    let raw_suffix = parts[1];
    let single_remainder = !raw_suffix.starts_with('/') || !raw_suffix[1..].contains('/');
    if !single_remainder {
        return expand_multi_globstar(
            word,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            env_vars,
            cwd,
        );
    }
    // GNU `**/foo*/` matches directories named foo* with the trailing slash
    // preserved: a trailing slash on a non-empty remainder means
    // directories-only with the pattern still applied.
    let trailing_slash = raw_suffix.len() > 1 && raw_suffix.ends_with('/');
    let dirs_only = raw_suffix == "/" || trailing_slash;
    let match_all = raw_suffix.is_empty();
    let suffix = raw_suffix.trim_matches('/');

    // rubash#5592: strip CTLESC / quoting escapes from the literal directory
    // prefix before opening it (`"my-dir"/**/f`, `my\-dir/**/f`), matching
    // GNU glob_filename's dequoted directory name.
    let dequoted_prefix = dequote_pathname(prefix);
    let logical_base_dir = if dequoted_prefix.is_empty() {
        ".".to_string()
    } else if dequoted_prefix == "/" {
        "/".to_string()
    } else {
        // GNU glob_filename hands glob_vector the directory string
        // verbatim (glob.c:1293-1299 dir_name + glob.c:1058-1109
        // glob_dir_to_array dir+name join): `sub//` + `**` emits
        // `sub//`-prefixed names, with the `**`'s own separator
        // supplying exactly one `/`. Drop only that boundary slash —
        // stripping every trailing slash loses the empty pathname
        // components GNU preserves (rubash#2709).
        dequoted_prefix
            .strip_suffix('/')
            .unwrap_or(&dequoted_prefix)
            .to_string()
    };
    // G-02: the walk's physical root anchors at the session cwd.
    let physical_base_dir = anchored_physical(&logical_base_dir, env_vars, cwd);

    let mut matches = Vec::new();
    // GNU `lib/**` includes the zero-depth match: the base directory itself
    // with its trailing slash preserved (`echo lib/**` starts with `lib/`).
    // A bare `**` (empty prefix) has no depth-0 operand to emit - the base is
    // the cwd and GNU prints no `./` entry.
    // The pure `prefix/**/` form (dirs_only with an empty suffix) has the
    // same zero-depth match — `d/**/` yields `d/` itself before `d/e/` —
    // but a patterned remainder (`**/foo*/`) does not: the base is only
    // emitted when it matches the pattern, which the walk handles
    // (rubash#1323).
    if (match_all || (dirs_only && suffix.is_empty()))
        && !prefix.is_empty()
        && logical_base_dir != "/"
    {
        let output = if dirs_only || !prefix.is_empty() {
            format!("{}/", logical_base_dir)
        } else {
            logical_base_dir.clone()
        };
        matches.push(output);
    }
    collect_globstar_matches(
        &logical_base_dir,
        &physical_base_dir,
        suffix,
        match_all,
        dirs_only,
        &mut matches,
        nocaseglob,
        dotglob,
        globskipdots,
        // glob.c glob_filename: the symlink skip in the walk applies
        // only when the directory part consists solely of `**` segments
        // (empty prefix here). Any literal prefix (`./`, `sub/`, `/`)
        // makes symlinked directories ordinary for the remaining
        // pattern (rubash#1672).
        !prefix.is_empty(),
        env_vars,
    );
    // A `./` prefix is part of every result GNU prints (`./**/` yields
    // `./ ./d/ ./d/e/`): the walk normalizes the base `.` away when
    // joining, so re-attach the literal prefix to the walked entries.
    // The zero-depth entry pushed above already carries it (`./`).
    if dequoted_prefix == "./" {
        for entry in &mut matches {
            if entry != "./" && !entry.starts_with("./") {
                *entry = format!("./{entry}");
            }
        }
    }

    let matches = apply_globignore(matches, env_vars);
    if matches.is_empty() {
        return unmatched_expansion(word, nullglob, failglob);
    }
    // GNU pathexp.c shell_glob_filename + sh_sortglob: the collected
    // globstar walk is re-sorted globally (byte order under C/POSIX via
    // strcoll_posixcmp, live collation otherwise).
    let mut matches = matches;
    globsort_matches(&mut matches, env_vars);
    PathnameExpansion::Matches(matches)
}

// GNU multi-globstar expansion. Adjacent ** segments collapse (**/** == **,
// a/**/** == a/** - probe-verified on WSL GNU 5.2.21: **/** lists every path
// exactly once, identical to **); a collapsed word re-enters the tested
// single-** path. Words keeping two or more non-adjacent ** segments
// (e.g. **/a/**) expand as a concatenation over every directory matching
// the prefix: each match contributes its own subtree copy, so results
// repeat once per matching ancestor and nothing is deduplicated.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
mod multi;
use multi::expand_multi_globstar;

pub(super) fn unmatched_expansion(word: &str, nullglob: bool, failglob: bool) -> PathnameExpansion {
    if failglob {
        // GNU prints the failglob diagnostic with the word after quote
        // processing (the CTLESC-protected characters decoded, unquoted
        // backslash escapes removed): `arr=("dir"/zzz*)` under failglob
        // reports `no match: dir/zzz*`, not the raw quoting. dequote_
        // pathname performs that same reduction, so the Fail payload that
        // callers print never leaks CTLESC carriers.
        PathnameExpansion::Fail(dequote_pathname(word))
    } else if nullglob {
        PathnameExpansion::Matches(Vec::new())
    } else {
        PathnameExpansion::NoMatch
    }
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn collect_globstar_matches<S: BuildHasher>(
    logical_dir: &str,
    physical_dir: &Path,
    suffix: &str,
    match_all: bool,
    dirs_only: bool,
    matches: &mut Vec<String>,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    follow_symlink_suffix: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
) {
    // G-02: list the carried physical directory, not the logical form.
    let entries = match shell_directory_entries_in(physical_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut names = synthetic_dot_names(suffix, globskipdots);
    names.extend(entries.iter().map(|entry| entry.name.clone()));
    // GNU glob.c sorts each directory's entries during the depth-first
    // walk; the single-** caller re-sorts the full list globally via
    // sh_sortglob, so `builtins.o` orders beside `builtins/...`.
    crate::locale::sort_collated(&mut names);
    let include_dotfiles =
        dotglob || suffix.starts_with('.') || globignore_patterns(env_vars).is_some();
    for name in names {
        if name.starts_with('.') && !include_dotfiles {
            continue;
        }
        let physical_path = entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| physical_dir.join(&name));
        // GNU globstar output uses plain relative paths: the cwd-relative
        // base `.` contributes no `./` prefix to matched entries (glob.c
        // globstar expansion - `echo **` yields `a a/aa b` not `./a ./a/aa
        // ./b`). Keep `.` for the directory read but normalize it away in
        // the joined logical path.
        let join_prefix = if logical_dir == "." { "" } else { logical_dir };
        let logical_path = join_path_segment(join_prefix, &name);
        let is_dir = physical_path.is_dir();
        // dirs_only is checked before match_all so the multi-globstar final
        // ** can reuse this routine for directories-only emission while
        // still applying a pattern (**/foo*/ -> suffix "foo*").
        let matched = if dirs_only {
            if suffix.is_empty() {
                is_dir
            } else if nocaseglob {
                is_dir && case_pattern_matches_nocase(suffix, &name)
            } else {
                is_dir && super::case_pattern_matches(suffix, &name)
            }
        } else if match_all {
            true
        } else if nocaseglob {
            case_pattern_matches_nocase(suffix, &name)
        } else {
            super::case_pattern_matches(suffix, &name)
        };
        if matched {
            let output = if dirs_only {
                format!("{}/", logical_path)
            } else {
                logical_path.clone()
            };
            matches.push(output);
        }
        // Recurse into real directories only: GNU never follows symlinked
        // directories during ** recursion (loop avoidance; the symlink
        // itself still appears as a matched entry above).
        let is_symlink = std::fs::symlink_metadata(&physical_path)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if is_dir && !is_symlink && name != "." && name != ".." {
            collect_globstar_matches(
                &logical_path,
                &physical_path,
                suffix,
                match_all,
                dirs_only,
                matches,
                nocaseglob,
                dotglob,
                globskipdots,
                follow_symlink_suffix,
                env_vars,
            );
        }
        // glob.c glob_filename (the all_starstar symlink special case):
        // the recursion skip above is GNU's rule only when the pattern's
        // directory part consists solely of `**` segments. With a literal
        // prefix (`./**/*.txt`, `sub/**/*.txt`, an absolute prefix —
        // follow_symlink_suffix), a symlinked directory enumerated by
        // the walk is treated as an ordinary directory for the REMAINING
        // pattern: the suffix is applied to its entries, one level, with
        // no recursion into it (so `sub/**/g.txt` still never reaches
        // `sub/linkd/deep/g.txt`). A suffix-free remainder (bare
        // `PREFIX/**`, pure `PREFIX/**/`) is the enumeration itself and
        // applies nothing (rubash#1672).
        if follow_symlink_suffix
            && !suffix.is_empty()
            && is_dir
            && is_symlink
            && name != "."
            && name != ".."
        {
            if let Ok(sub_entries) = shell_directory_entries_in(&physical_path) {
                for sub in &sub_entries {
                    let sub_name = &sub.name;
                    if sub_name == "." || sub_name == ".." {
                        continue;
                    }
                    if sub_name.starts_with('.') && !include_dotfiles {
                        continue;
                    }
                    let sub_is_dir = sub.path.is_dir();
                    let sub_matched = if dirs_only {
                        if nocaseglob {
                            sub_is_dir && case_pattern_matches_nocase(suffix, sub_name)
                        } else {
                            sub_is_dir && super::case_pattern_matches(suffix, sub_name)
                        }
                    } else if nocaseglob {
                        case_pattern_matches_nocase(suffix, sub_name)
                    } else {
                        super::case_pattern_matches(suffix, sub_name)
                    };
                    if sub_matched {
                        let sub_logical = join_path_segment(&logical_path, sub_name);
                        matches.push(if dirs_only {
                            format!("{}/", sub_logical)
                        } else {
                            sub_logical
                        });
                    }
                }
            }
        }
    }
}
