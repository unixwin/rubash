use super::*;

impl Executor {
    /// GNU variables.c initialize_dynamic_variables registers every dynamic
    /// parameter as a hash-table cell carrying a dynamic_value getter
    /// (INIT_DYNAMIC_VAR), so `declare -p NAME` renders the CURRENT dynamic
    /// value with the cell's attributes — `declare -i RANDOM="…"`,
    /// `declare -- LINENO="…"`, `declare -a GROUPS=([0]="0")` — re-evaluated
    /// at display time (rubash#541). None when the name is not a registered
    /// dynamic variable or was `unset` (variables.c:3839 unbind_variable
    /// removes the cell for the rest of the shell's lifetime).
    pub(in crate::executor) fn dynamic_declaration_view(&self, name: &str) -> Option<String> {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return None;
        }
        // rubash#2720: a shadowed name renders as its plain binding (the
        // declare storage path below answers) — GNU print_var_list
        // renders the cell find_variable returns, and the local/tempenv
        // cell is a plain one (`declare -- SECONDS="42"` inside the
        // function, not the provider's `declare -i`). PIPESTATUS is
        // exempt: its arms below dispatch on the shadow-aware shape.
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return None;
        }
        // rubash#1394: BASH_ARGC/BASH_ARGV are dynamic stack arrays
        // whose scalar getter does not exist (dynamic_parameter_value
        // has no arm for them and returns None), so render them here
        // from the composed views BEFORE the scalar-value gate below —
        // the same views element reads use (variables.c get_bashargcv
        // materializes the bottom frame on a top-level read; inside a
        // function the arrays stay unmaterialized without extdebug and
        // render as ()).
        if matches!(name, "BASH_ARGC" | "BASH_ARGV") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_ARGC" {
                self.bash_argc_view()
            } else {
                self.bash_argv_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#1872: BASH_SOURCE/BASH_LINENO are the same class —
        // dynamic stack arrays (variables.c push_source / execute_
        // function array_push) whose env mirror cells only refresh at
        // source-frame push/pop, so a declare after any function call
        // printed the frozen cell (a returned function's frame on top,
        // the pushed call line missing). Render from the composed
        // views element reads use, before the scalar gate below.
        if matches!(name, "BASH_SOURCE" | "BASH_LINENO") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_SOURCE" {
                self.dynamic_stack_array_values("BASH_SOURCE")
                    .unwrap_or_default()
            } else {
                self.bash_lineno_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#2770: FUNCNAME is the same class — a dynamic stack
        // array (variables.c:1835-1839 init_funcname_var:
        // INIT_DYNAMIC_ARRAY_VAR with att_invisible|att_noassign);
        // make_funcname_visible (variables.c:1812-1824) clears
        // att_invisible at function entry. GNU show_var_attributes
        // (builtins/setattr.def:510-511) prints an invisible array
        // as its bare name (`declare -a FUNCNAME` at depth 0), and
        // with elements once visible. Render from the composed view
        // element reads use, before the scalar gate below — the
        // scalar getter is element 0, so the declaration match would
        // otherwise fall through (the named-print seed covered only
        // the named form; listings never saw the live stack).
        if name == "FUNCNAME" {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = self
                .dynamic_stack_array_values("FUNCNAME")
                .unwrap_or_default();
            if values.is_empty() {
                return Some(format!("declare -a{readonly}{exported} FUNCNAME"));
            }
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} FUNCNAME=({elements})"
            ));
        }
        let value = match self.dynamic_parameter_value(name) {
            Some(value) => value,
            // PIPESTATUS renders from the cell shape in the match
            // below, not from this scalar getter: the getter returns
            // None for an absent or valueless cell (the $PIPESTATUS
            // read view, variables.c:6291), which must not gate the
            // declaration view off — a valueless cell still renders
            // (`declare -r PIPESTATUS` after a bare `readonly
            // PIPESTATUS`), and the env-table fallback would bake the
            // static ARRAY mark into its flags (rubash#1364).
            None if name == "PIPESTATUS" => String::new(),
            None => return None,
        };
        let quoted = sh_double_quote_text(&value);
        // mk_env_string/declare -p read the getter's CURRENT value through
        // the cell's attributes: an exported dynamic variable renders
        // `declare -ix …` (GNU: `export RANDOM=42; declare -p RANDOM` shows
        // the next draw with -ix, rubash#541).
        let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
            "x"
        } else {
            ""
        };
        // rubash#1366: readonly flag must also be displayed (GNU shows
        // `declare -ar GROUPS` and `declare -r LINENO` after `readonly`).
        let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            "r"
        } else {
            ""
        };
        match name {
            // GNU variables.c:1858-1875 initialize_dynamic_variables:
            // RANDOM/SRANDOM/BASHPID each get VSETATTR(att_integer), and
            // HISTCMD's INIT_DYNAMIC_VAR (variables.c:1873) is likewise
            // followed by VSETATTR(v, att_integer) — `declare -p HISTCMD`
            // is `declare -i HISTCMD="..."`, not `declare --`
            // (rubash#1492).
            "RANDOM" | "SECONDS" | "SRANDOM" | "BASHPID" | "HISTCMD" => {
                Some(format!("declare -i{readonly}{exported} {name}={quoted}"))
            }
            "GROUPS" => {
                let elements = groups_words()
                    .iter()
                    .enumerate()
                    .map(|(index, group)| format!("[{index}]={}", sh_double_quote_text(group)))
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(format!(
                    "declare -a{readonly}{exported} {name}=({elements})"
                ))
            }
            // GNU: `declare -p PIPESTATUS` renders the live array as
            // `declare -a PIPESTATUS=([0]="1" [1]="0")` (rubash#1363),
            // a scalar cell as `declare -- PIPESTATUS="99"`, and a
            // valueless cell as its attribute string (`declare -r
            // PIPESTATUS` for a readonly declaration, `declare -a
            // PIPESTATUS` when created with -a). An absent cell is
            // not found. Every non-absent shape renders here: the
            // print fallback consults the table's static array mark
            // and would emit `-a` for all of them (rubash#1364).
            "PIPESTATUS" => {
                // Attribute flags in declaration_scalar_attrs order
                // (builtins/declare/output.rs): the static ARRAY mark
                // init sets names PIPESTATUS's nominal type, so the
                // table fallback would render `-a` for every shape —
                // only a live array (or the att_array valueless cell)
                // carries it in GNU (rubash#1363/#1364).
                let flag = |key: &str, letter: &'static str| -> &'static str {
                    if is_marked_var(&self.shell_state.env_vars, key, "PIPESTATUS") {
                        letter
                    } else {
                        ""
                    }
                };
                let iflag = flag(INTEGER_VARS, "i");
                let nflag = flag(NAMEREF_VARS, "n");
                let rflag = flag(READONLY_VARS, "r");
                let tflag = flag(TRACE_VARS, "t");
                let lflag = flag(LOWERCASE_VARS, "l");
                let uflag = flag(UPPERCASE_VARS, "u");
                let cflag = flag(CAPCASE_VARS, "c");
                match self.shell_state.pipestatus_shape {
                    crate::shell::state::PipestatusShape::LiveArray => {
                        // Real indices (rubash#1364 R3): a sparse
                        // cell declares as ([2]="0"), never renumbered.
                        let elements = self
                            .pipestatus_entries()
                            .iter()
                            .map(|(index, status)| {
                                format!("[{index}]={}", sh_double_quote_text(status))
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        Some(format!(
                            "declare -a{rflag}{exported} PIPESTATUS=({elements})"
                        ))
                    }
                    crate::shell::state::PipestatusShape::Scalar => {
                        let flags =
                            format!("{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}");
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        let value = self
                            .shell_state
                            .env_vars
                            .get("PIPESTATUS")
                            .cloned()
                            .unwrap_or_default();
                        Some(format!(
                            "declare {flags} PIPESTATUS={}",
                            sh_double_quote_text(&value)
                        ))
                    }
                    crate::shell::state::PipestatusShape::Valueless
                    | crate::shell::state::PipestatusShape::ValuelessArray => {
                        let aflag = if self.shell_state.pipestatus_shape
                            == crate::shell::state::PipestatusShape::ValuelessArray
                        {
                            "a"
                        } else {
                            ""
                        };
                        let flags = format!(
                            "{aflag}{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}"
                        );
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        Some(format!("declare {flags} PIPESTATUS"))
                    }
                    crate::shell::state::PipestatusShape::Absent => None,
                }
            }
            "EPOCHSECONDS" | "EPOCHREALTIME" | "BASH_MONOSECONDS" | "LINENO" | "BASH_SUBSHELL"
            | "BASH_ARGV0" | "BASH_COMMAND" => {
                let flags = format!("{readonly}{exported}");
                let flags = if flags.is_empty() {
                    "--".to_string()
                } else {
                    format!("-{flags}")
                };
                Some(format!("declare {flags} {name}={quoted}"))
            }
            _ => None,
        }
    }
}

mod arith_and_set;
mod frame_stack;
