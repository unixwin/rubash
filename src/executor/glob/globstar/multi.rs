use super::*;

#[path = "multi/paths.rs"]
mod paths;
use paths::collect_multi_globstar_paths;

pub(super) fn expand_multi_globstar<S: BuildHasher>(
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
    // rubash#5592: resolve any contiguous literal prefix before the first
    // glob / `**` segment directly via `dequote_pathname` + `anchored_physical`
    // instead of enumerating from `/` or `.`. Listing `/` misses Windows drive
    // roots (`/c/...`, `C:/...`), and component-by-component directory scans
    // also fail on dotdir, symlink, or unreadable-parent literal prefixes.
    let extglob = shopt_enabled(env_vars, "extglob");
    let literal_prefix_len = segments
        .iter()
        .take_while(|segment| {
            **segment != "**" && (segment.is_empty() || !unquoted_glob_pattern_p(segment, extglob))
        })
        .count();
    let mut start_index = 0usize;
    let mut base_owned: Option<String> = None;
    let mut physical_base = if absolute {
        shell_path_to_windows("/", env_vars)
    } else {
        cwd.to_path_buf()
    };
    if literal_prefix_len > 0 {
        let joined = segments[..literal_prefix_len]
            .iter()
            .map(|segment| dequote_pathname(segment))
            .collect::<Vec<_>>()
            .join("/");
        let candidate_logical = if absolute {
            format!("/{joined}")
        } else {
            joined
        };
        let candidate_physical = anchored_physical(&candidate_logical, env_vars, cwd);
        if candidate_physical.is_dir() {
            start_index = literal_prefix_len;
            base_owned = Some(candidate_logical);
            physical_base = candidate_physical;
        } else if !nocaseglob {
            return unmatched_expansion(word, nullglob, failglob);
        }
    }
    let base = base_owned
        .as_deref()
        .unwrap_or(if absolute { "/" } else { "." });
    let mut matches = Vec::new();
    collect_multi_globstar_paths(
        &segments,
        start_index,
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
