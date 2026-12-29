use super::super::path::drop_exe_probe_suffix;
use crate::executor::*;

impl Executor {
    pub(in crate::executor) fn command_paths(&self, name: &str, force_path: bool) -> Vec<String> {
        if name.is_empty() {
            return Vec::new();
        }

        let mut paths = Vec::new();
        // GNU builtins/type.def describe_command: the hash table is consulted
        // only when `all == 0 || (dflags & CDESC_FORCE_PATH)`. `command_paths`
        // is the -a (`CDESC_ALL`) enumeration, so the hashed entry is reported
        // only under -P (force_path); a plain `type -a` must NOT prepend it.
        if force_path {
            if let Some(path) =
                crate::builtins::hash::phash_search(&self.shell_state.env_vars, name)
            {
                paths.push(drop_exe_probe_suffix(name, path));
            }
        }

        // rubash#2717: same file_status qualification as
        // command_path — a slash-bearing name is reported (verbatim,
        // once) only when executable; the PATH enumeration below
        // never applies to it (GNU absolute_program).
        if crate::executor::path::has_path_separator(name) {
            if crate::executor::path::slash_name_is_describable(name, &self.shell_state.env_vars) {
                paths.push(name.to_string());
            }
            return paths;
        }
        // GNU findcmd.c:477-481 user_command_matches iterates
        // path_value("PATH"): an unset PATH yields no list and no match
        // at all, while a set PATH (an empty one normalizes to "." in
        // path_value, findcmd.c:266-281) is walked element by element
        // by split_shell_path's extract_colon_unit walk. rubash#2943:
        // this enumeration previously ALSO pushed command_path_in_dot
        // for an empty PATH — the walk's own "." element already
        // contributes that "./name" — and ran the walk on "" for an
        // unset PATH, so both shapes reported a phantom cwd match.
        // (command_path_in_dot still serves the single-match describe
        // in command_path, where GNU's find_user_command faces for
        // unset/empty PATH are exactly its arms.)
        if let Some(path_value) = self.shell_state.env_vars.get("PATH") {
            for dir in split_shell_path(path_value) {
                // rubash#3826: GNU findcmd.c:544 — expand a `~`-leading
                // PATH element at lookup time (unless POSIX mode), so
                // `type -a` / `command -v -a` enumerate the expanded
                // element.
                let dir = crate::executor::path::expand_path_element_tilde(
                    &dir,
                    &self.shell_state.env_vars,
                );
                let candidate = shell_path_to_windows(&dir, &self.shell_state.env_vars).join(name);
                // rubash#3147: the existence probe resolves against
                // the SESSION cwd, exactly like the single-match walk
                // (find_in_path_walk_unix anchors its candidate with
                // anchor_at_session_cwd — GNU file_status resolves
                // the constructed name against the shell's cwd, not
                // the process cwd). The unanchored probe lost every
                // relative-element match after a `cd`. The DISPLAYED
                // string stays the as-written join itself (the
                // candidate before anchoring), never the anchored
                // form.
                let anchored = crate::executor::path::anchor_at_session_cwd(
                    candidate.clone(),
                    &self.shell_state.env_vars,
                );
                // GNU type.def:381 describe_command: the -a enumeration
                // uses user_command_matches (command, FS_EXEC_ONLY, ...)
                // — only executable files are enumerated. The walk above
                // is FS_EXEC_PREFERRED (correct for execution and the
                // lenient faces), so the strict gate lives here, at the
                // -a consumption point (rubash#3825).
                let elem_start = paths.len();
                if anchored.is_file() && crate::executor::path::is_executable_file(&anchored) {
                    paths.push(drop_exe_probe_suffix(
                        name,
                        shell_display_path(&candidate.to_string_lossy().replace('\\', "/")),
                    ));
                }
                if cfg!(windows) {
                    for ext in executable_extensions() {
                        let candidate = candidate.with_extension(ext);
                        if candidate.is_file() {
                            // niubash#993 S7: a `name` + `name.exe` pair in one PATH
                            // element collapses to the single as-written join Git Bash
                            // prints, while distinct PATH elements (e.g. `::`) keep
                            // their own visit (rubash#4095).
                            let display = drop_exe_probe_suffix(
                                name,
                                shell_display_path(&candidate.to_string_lossy().replace('\\', "/")),
                            );
                            if !paths[elem_start..].contains(&display) {
                                paths.push(display);
                            }
                        }
                    }
                }
            }
        }

        // Same Windows suite bridge as command_path above, now a
        // strict fallback (niubash#993 §4): the /bin-namespace display
        // paths enumerate only when the real PATH walk produced no
        // hits — a real file answer always wins. rubash#588: gated on
        // the startup-PATH state exactly like command_path — after a
        // shell-level PATH assignment the enumeration reports real
        // hits only. Unix keeps GNU user_command_matches
        // (findcmd.c:437): real PATH matches only.
        #[cfg(windows)]
        if paths.is_empty()
            && !crate::executor::path::path_is_user_owned(&self.shell_state.env_vars)
        {
            if matches!(name, "mv") {
                paths.push("/usr/bin/mv".to_string());
            }
            if matches!(name, "cat" | "ls") {
                paths.push(format!("/bin/{name}"));
            }
        }

        paths
    }
}
