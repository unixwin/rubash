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

    let logical_base_dir = if prefix.is_empty() {
        ".".to_string()
    } else if prefix == "/" {
        "/".to_string()
    } else {
        // GNU glob_filename hands glob_vector the directory string
        // verbatim (glob.c:1293-1299 dir_name + glob.c:1058-1109
        // glob_dir_to_array dir+name join): `sub//` + `**` emits
        // `sub//`-prefixed names, with the `**`'s own separator
        // supplying exactly one `/`. Drop only that boundary slash —
        // stripping every trailing slash loses the empty pathname
        // components GNU preserves (rubash#2709).
        prefix.strip_suffix('/').unwrap_or(prefix).to_string()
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
    if prefix == "./" {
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
fn expand_multi_globstar<S: BuildHasher>(
    word: &str,
    nullglob: bool,
    failglob: bool,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &Path,
) -> PathnameExpansion {
    let absolute = word.starts_with('/');
    let dirs_only = word.len() > 1 && word.ends_with('/');
    let core = word.trim_matches('/');
    let mut segments: Vec<&str> = Vec::new();
    let mut collapsed = false;
    for segment in core.split('/') {
        // Empty components are kept: inside a contiguous literal prefix
        // they are part of the verbatim directory string GNU hands to
        // glob_vector (`sub//` in `sub//**/x`), and after a `**` they
        // are the `//` boundary that changes `**`'s arity (`**//x`
        // demands at least one directory level). Only `**` separated
        // from a previous `**` solely by slashes folds — glob.c:1188-
        // 1210 skips `**`+`/`* sequences, so the empty components
        // between the folded `**`s are dropped with them (rubash#2709).
        if segment == "**" && segments.iter().rfind(|s| !s.is_empty()) == Some(&"**") {
            collapsed = true;
            while segments.last() == Some(&"") {
                segments.pop();
            }
            continue;
        }
        segments.push(segment);
    }
    let star_count = segments.iter().filter(|segment| **segment == "**").count();
    if collapsed && star_count <= 1 {
        let rebuilt = format!(
            "{}{}{}",
            if absolute { "/" } else { "" },
            segments.join("/"),
            if dirs_only { "/" } else { "" }
        );
        let mut expanded = globstar_expand(
            &rebuilt,
            nullglob,
            failglob,
            nocaseglob,
            dotglob,
            globskipdots,
            env_vars,
            cwd,
        );
        if !dirs_only {
            if let PathnameExpansion::Matches(values) = expanded {
                let base = segments
                    .iter()
                    .take_while(|segment| **segment != "**")
                    .copied()
                    .collect::<Vec<_>>()
                    .join("/");
                let slash_base = format!("{base}/");
                expanded = PathnameExpansion::Matches(
                    values
                        .into_iter()
                        .map(|value| {
                            if value == slash_base {
                                base.clone()
                            } else {
                                value
                            }
                        })
                        .collect(),
                );
            }
        }
        return expanded;
    }
    let base = if absolute { "/" } else { "." };
    // G-02: a relative multi-globstar walk roots at the session cwd.
    let physical_base = if absolute {
        shell_path_to_windows(base, env_vars)
    } else {
        cwd.to_path_buf()
    };
    let mut matches = Vec::new();
    collect_multi_globstar_paths(
        &segments,
        0,
        base,
        &physical_base,
        dirs_only,
        &mut matches,
        nocaseglob,
        dotglob,
        globskipdots,
        absolute,
        env_vars,
        true,
        false,
    );
    crate::locale::sort_collated(&mut matches);
    let matches = apply_globignore(matches, env_vars);
    if matches.is_empty() {
        return unmatched_expansion(word, nullglob, failglob);
    }
    PathnameExpansion::Matches(matches)
}

// Collects the directories reachable from (logical, physical) without ever
// following symlinks, depth-first with each directory level sorted, self
// first. Hidden directories are skipped unless dotglob.
#[allow(dead_code)]
fn star_descend(logical: &str, physical: &Path, out: &mut Vec<(String, PathBuf)>, dotglob: bool) {
    // G-02: the walk carries the physical directory explicitly.
    let entries = match shell_directory_entries_in(physical) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    crate::locale::sort_collated(&mut names);
    for name in names {
        if name.starts_with('.') && !dotglob {
            continue;
        }
        if name == "." || name == ".." {
            continue;
        }
        let child_physical = entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| physical.join(&name));
        if !child_physical.is_dir() {
            continue;
        }
        let is_symlink = std::fs::symlink_metadata(&child_physical)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if is_symlink {
            continue;
        }
        let child_logical = join_path_segment(if logical == "." { "" } else { logical }, &name);
        out.push((child_logical.clone(), child_physical.clone()));
        star_descend(&child_logical, &child_physical, out, dotglob);
    }
}

// Enumerate each globstar transition independently. Keeping the zero-depth and
// consuming transitions as separate recursive branches preserves GNU's real
// multiplicity for non-adjacent globstars; the final sort restores pathname
// expansion ordering after those branches have been concatenated.
//
// `literal_run` tracks whether every component consumed so far has been a
// non-glob literal — GNU's dir_name, which glob_vector uses verbatim: a `//`
// inside that run is a real `/` in the result (`x//y` → `x//y`), while a `//`
// after a `**` or a matched glob component is only a frame boundary
// (`s*//c.txt` → `sub/c.txt`). `self_slash` carries, for a pattern ending in
// `**`, whether that `**`'s directory string ends at a literal boundary —
// GNU emits the dir verbatim (`x/**` → `x/`, `x//**` → `x//`) while a dir
// reached by matching has no extra separator (`x/*/**` → `x/y`).
#[allow(clippy::too_many_arguments)]
// env_vars is only forwarded down the recursion; it stays so every glob
// walker in this module shares the same traversal signature.
#[allow(clippy::only_used_in_recursion)]
fn collect_multi_globstar_paths<S: BuildHasher>(
    segments: &[&str],
    index: usize,
    logical: &str,
    physical: &Path,
    dirs_only: bool,
    matches: &mut Vec<String>,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    absolute: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    literal_run: bool,
    self_slash: bool,
) {
    if index == segments.len() {
        if logical != "." && (!dirs_only || physical.is_dir()) {
            matches.push(
                if dirs_only || (self_slash && segments.last() == Some(&"**")) {
                    format!("{}/", logical)
                } else {
                    logical.to_string()
                },
            );
        }
        return;
    }
    let segment = segments[index];
    if segment.is_empty() {
        // Empty pathname component: still the verbatim literal prefix —
        // it contributes a real `/` (`x//` + `y` → `x//y`). After a
        // `**` or glob-matched component it is only GNU's frame
        // boundary and changes nothing in the name (`sub//**` keeps
        // `sub//` via the earlier literal-run components, `s*//x` →
        // `sub/x`). rubash#2709.
        let next_logical;
        let logical = if literal_run {
            next_logical = format!("{logical}/");
            &next_logical
        } else {
            logical
        };
        collect_multi_globstar_paths(
            segments,
            index + 1,
            logical,
            physical,
            dirs_only,
            matches,
            nocaseglob,
            dotglob,
            globskipdots,
            absolute,
            env_vars,
            literal_run,
            self_slash,
        );
        return;
    }
    if segment == "**" {
        // GNU glob_vector adds the scanned directory itself to the `**`
        // enumeration (GX_ADDCURDIR, glob.c:772-784, 936-959). When `**`
        // is followed by empty components (`**//x`) the folded `**/`
        // frame is in directory position and the `""` cwd placeholder
        // is dropped — the `dname[0]=='\0' && filename[0]` rescue at
        // glob.c:1348-1417 does not fire because the frame's filename
        // is empty. The `**` then must consume at least one real level:
        // `**//e.txt` yields `sub/deep/e.txt`, never `e.txt` itself,
        // while `**/e.txt` still matches at depth zero (rubash#2709).
        let cwd_self_blocked =
            logical == "." && segments.get(index + 1).is_some_and(|next| next.is_empty());
        if !cwd_self_blocked {
            collect_multi_globstar_paths(
                segments,
                index + 1,
                logical,
                physical,
                dirs_only,
                matches,
                nocaseglob,
                dotglob,
                globskipdots,
                absolute,
                env_vars,
                false,
                literal_run,
            );
        }
        let entries = match shell_directory_entries_in(physical) {
            Ok(entries) => entries,
            Err(_) => return,
        };
        let mut names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
        crate::locale::sort_collated(&mut names);
        for name in names {
            if (name.starts_with('.') && !dotglob) || name == "." || name == ".." {
                continue;
            }
            let child_physical = entries
                .iter()
                .find(|entry| entry.name == name)
                .map(|entry| entry.path.clone())
                .unwrap_or_else(|| physical.join(&name));
            let child_logical = join_path_segment(if logical == "." { "" } else { logical }, &name);
            let is_dir = child_physical.is_dir();
            let is_symlink = std::fs::symlink_metadata(&child_physical)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            if is_symlink {
                // glob.c glob_filename (the all_starstar symlink special
                // case): what a symlinked directory enumerated by `**`
                // contributes depends on the rest of the pattern.
                if index + 1 == segments.len() {
                    // `**` is the final segment: the link itself is a
                    // match (globstar3.sub: `c` for `**`, `c/` for `**/`).
                    if !dirs_only || is_dir {
                        matches.push(if dirs_only {
                            format!("{child_logical}/")
                        } else {
                            child_logical.clone()
                        });
                    }
                } else if absolute || segments[..index].iter().any(|s| *s != "**") {
                    // The directory part is not all-`**` (a literal or
                    // absolute prefix precedes this `**`): the remaining
                    // segments are applied inside the linked directory.
                    // The recursive call consumes the next segment, so
                    // the `**` enumeration itself still never descends
                    // into the link (rubash#1672, multi-segment forms).
                    collect_multi_globstar_paths(
                        segments,
                        index + 1,
                        &child_logical,
                        &child_physical,
                        dirs_only,
                        matches,
                        nocaseglob,
                        dotglob,
                        globskipdots,
                        absolute,
                        env_vars,
                        false,
                        self_slash,
                    );
                }
                // All-`**` prefix with segments remaining: the link
                // contributes nothing — it is skipped, never emitted as
                // a bare final match (rubash#1671: `**/deep/*` used to
                // append every cwd symlink name, dangling included).
                continue;
            }
            if index + 1 < segments.len() && !is_dir {
                continue;
            }
            collect_multi_globstar_paths(
                segments,
                index,
                &child_logical,
                &child_physical,
                dirs_only,
                matches,
                nocaseglob,
                dotglob,
                globskipdots,
                absolute,
                env_vars,
                false,
                self_slash,
            );
        }
        return;
    }
    // `.`/`..` are literal directory components, not entry names: GNU's
    // dir_name carries them verbatim and the frame recurses into the same
    // or the parent directory (`.//**//e.txt` → `.//e.txt` +
    // `.//sub/deep/e.txt`). They never appear in a directory listing, so
    // they must bypass the entry match below. rubash#2709.
    if segment == "." || segment == ".." {
        let child_logical = join_path_segment(if logical == "." { "" } else { logical }, segment);
        collect_multi_globstar_paths(
            segments,
            index + 1,
            &child_logical,
            &physical.join(segment),
            dirs_only,
            matches,
            nocaseglob,
            dotglob,
            globskipdots,
            absolute,
            env_vars,
            literal_run,
            self_slash,
        );
        return;
    }
    let entries = match shell_directory_entries_in(physical) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    crate::locale::sort_collated(&mut names);
    for name in names {
        if (name.starts_with('.') && !dotglob) || name == "." || name == ".." {
            continue;
        }
        let matched = if nocaseglob {
            case_pattern_matches_nocase(segment, &name)
        } else {
            super::case_pattern_matches(segment, &name)
        };
        if !matched {
            continue;
        }
        let child_physical = entries
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.path.clone())
            .unwrap_or_else(|| physical.join(&name));
        let child_logical = join_path_segment(if logical == "." { "" } else { logical }, &name);
        if index + 1 < segments.len() {
            let is_symlink = std::fs::symlink_metadata(&child_physical)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false);
            if !child_physical.is_dir() || is_symlink {
                continue;
            }
        }
        // Once a glob-bearing component has been matched, the verbatim
        // literal dir prefix is over: later `//`s are frame boundaries
        // (`s*//c.txt` → `sub/c.txt`, glob.c's dir_name recursion).
        let child_literal_run =
            literal_run && !unquoted_glob_pattern_p(segment, shopt_enabled(env_vars, "extglob"));
        collect_multi_globstar_paths(
            segments,
            index + 1,
            &child_logical,
            &child_physical,
            dirs_only,
            matches,
            nocaseglob,
            dotglob,
            globskipdots,
            absolute,
            env_vars,
            child_literal_run,
            self_slash,
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
fn collect_multi_globstar<S: BuildHasher>(
    segments: &[&str],
    logical_base: &str,
    physical_base: &Path,
    dirs_only: bool,
    matches: &mut Vec<String>,
    nocaseglob: bool,
    dotglob: bool,
    globskipdots: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
) {
    let last = segments.len() - 1;
    let mut work: Vec<(String, PathBuf)> =
        vec![(logical_base.to_string(), physical_base.to_path_buf())];
    for (index, segment) in segments.iter().enumerate() {
        let is_last = index == last;
        if *segment == "**" {
            let mut expanded: Vec<(String, PathBuf)> = Vec::new();
            for (logical, physical) in &work {
                expanded.push((logical.clone(), physical.clone()));
                star_descend(logical, physical, &mut expanded, dotglob);
            }
            work = expanded;
            if is_last {
                for (logical, physical) in &work {
                    collect_globstar_matches(
                        logical,
                        physical,
                        "",
                        true,
                        dirs_only,
                        matches,
                        nocaseglob,
                        dotglob,
                        globskipdots,
                        false,
                        env_vars,
                    );
                }
            }
        } else {
            let mut next: Vec<(String, PathBuf)> = Vec::new();
            for (logical, physical) in &work {
                let entries = match shell_directory_entries_in(physical) {
                    Ok(entries) => entries,
                    Err(_) => continue,
                };
                let mut names: Vec<String> =
                    entries.iter().map(|entry| entry.name.clone()).collect();
                crate::locale::sort_collated(&mut names);
                for name in names {
                    if name.starts_with('.') && !dotglob {
                        continue;
                    }
                    if name == "." || name == ".." {
                        continue;
                    }
                    let matched = if nocaseglob {
                        case_pattern_matches_nocase(segment, &name)
                    } else {
                        super::case_pattern_matches(segment, &name)
                    };
                    if !matched {
                        continue;
                    }
                    let child_physical = entries
                        .iter()
                        .find(|entry| entry.name == name)
                        .map(|entry| entry.path.clone())
                        .unwrap_or_else(|| physical.join(&name));
                    let child_logical =
                        join_path_segment(if logical == "." { "" } else { logical }, &name);
                    let is_dir = child_physical.is_dir();
                    if is_last {
                        if !dirs_only || is_dir {
                            let output = if dirs_only {
                                format!("{}/", child_logical)
                            } else {
                                child_logical.clone()
                            };
                            matches.push(output);
                        }
                    } else if is_dir {
                        let is_symlink = std::fs::symlink_metadata(&child_physical)
                            .map(|meta| meta.file_type().is_symlink())
                            .unwrap_or(false);
                        if !is_symlink {
                            next.push((child_logical, child_physical));
                        }
                    }
                }
            }
            work = next;
        }
    }
}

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
