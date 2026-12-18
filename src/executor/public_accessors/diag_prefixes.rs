use super::super::*;
use std::hash::BuildHasher;

impl Executor {
    /// GNU error.c get_name_for_error's interactive branch: `base_pathname
    /// (shell_name)` — the basename of the name the shell was invoked under
    /// ("/usr/local/bin/bash" -> "bash"), never the full path. shell_name
    /// comes from argv[0] (shell.c set_shell_name) unless BASH_ARGV0
    /// replaced it (variables.c:1547 set_argv0), which is why
    /// __RUBASH_SHELL_NAME (argv[0], main.rs) is consulted before the
    /// BASH_ARGV0 fallback. rubash#162 N6: this prolog used to print the
    /// full executable path.
    pub(in crate::executor) fn interactive_shell_basename<S: BuildHasher>(
        env_vars: &HashMap<String, String, S>,
    ) -> String {
        // rubash#3355: GNU error.c:115 get_name_for_error only takes
        // base_pathname(shell_name) when shell_name is non-empty
        // (`shell_name && *shell_name`); shell.c:1804-1805
        // set_shell_name already rescued an empty shell_name to
        // PROGRAM, so an empty carrier here means "no name" and the
        // terminal fallback is "bash", never "".
        let name = env_vars
            .get("__RUBASH_SHELL_NAME")
            .or_else(|| env_vars.get("BASH_ARGV0"))
            .map(String::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("bash");
        // base_pathname: text after the last path separator (both separators,
        // since a Windows argv[0] may use either).
        name.rsplit(['/', '\\']).next().unwrap_or(name).to_string()
    }

    pub fn diagnostic_prefix(&self) -> String {
        // GNU builtins/common.c:83-110 (builtin_error_prolog): builtin
        // errors (`cd`, `jobs`, `compgen: warning`, ...) print
        // `name: line N: cmd: ...` UNCONDITIONALLY — the gnu_errfmt gate
        // lives only in error.c error_prolog/parser_error, never here.
        // This is the builtin (ungated) shape; error_prolog-family
        // diagnostics (command not found, arithmetic, redirection,
        // completion-function lookup) use error_prefix() instead.
        // GNU error.c:75-86 (report_prolog): runtime errors (command not
        // found, file not found, etc.) use only get_name_for_error() —
        // BASH_SOURCE[0] or dollar_vars[0] — as the prolog name, with no
        // input-stream segment. The "-c:" segment is exclusive to
        // parser_error (error.c:300-316) which appends yy_input_name().
        // Interactive mode (shell reading input from a terminal) omits the
        // line segment entirely (error.c:88-120 get_name_for_error returns
        // only base_pathname(shell_name), no line number).
        if self.invocation_interactive() {
            // Interactive mode: report only the shell name, no line segment.
            // GNU error.c:88-120 (get_name_for_error) for interactive shells
            // returns base_pathname(shell_name) with no line number.
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }

        // Script/-c mode: line segment present. The name is the file
        // of the code currently executing (see current_error_file_name),
        // paired with __RUBASH_CURRENT_LINE, which tracks that same
        // innermost frame.
        let line = self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE");
        let script = self.current_error_file_name();
        match (script.as_deref(), line) {
            (Some(script), Some(line)) => {
                // Script mode: "script: line N:"
                format!("{script}: line {line}: ")
            }
            (None, Some(line)) => {
                // -c mode: "name: line N:" — the name is $0 via
                // get_name_for_error (error_report_name), not a
                // hardcoded "bash" (rubash#2714).
                format!("{}: line {line}: ", self.error_report_name())
            }
            _ => {
                // GNU error.c:88-120 (get_name_for_error): without a
                // script frame the prolog name is $0, falling back to
                // base_pathname(shell_name) (error_report_name).
                format!("{}: ", self.error_report_name())
            }
        }
    }

    /// Build the `Diag` prolog (Stage-2 ④ D3) for the current
    /// execution state, from the same inputs `diagnostic_prefix`
    /// reads: the interactive basename, the innermost script frame
    /// (`current_error_file_name`), the line
    /// (`__RUBASH_CURRENT_LINE`) and the `get_name_for_error` name.
    /// The `Prolog` is a plain value — the dispatcher hands it to
    /// `Diag::flush_with` after the call, only when the call
    /// recorded a diagnostic, so a builtin's diagnostics can no
    /// longer be written to the wrong stream (the A3-R1 shape
    /// becomes inexpressible in the type system once the builtins
    /// migrate in Phase 4) and a diagnostic-free call never pays
    /// the ~7µs build cost (E4, Stage-2 ④ Phase 2).
    pub(crate) fn diagnostic_prolog(&self) -> super::super::builtin_diag::Prolog {
        // `error_report_name` is `current_error_file_name` plus a
        // fallback chain: compose the BASH_SOURCE view once and feed
        // both fields from it (this handle is built per diagnostic
        // flush, and the view composition is its dominant cost).
        self.diagnostic_prolog_parts()
            .build(&self.shell_state.env_vars)
    }

    /// The deferred form of `diagnostic_prolog` for the declare
    /// family's in-context crossings (`builtin_diag::PrologParts`):
    /// only the two fields that do not derive from the variable
    /// table are composed here; the rest is composed at the
    /// diagnostic site from the table, so a diagnostic-free
    /// declare/local call pays nothing (E4).
    pub(crate) fn diagnostic_prolog_parts(&self) -> super::super::builtin_diag::PrologParts {
        super::super::builtin_diag::PrologParts::Executor {
            script_file: self.current_error_file_name(),
            interactive: self.invocation_interactive(),
        }
    }

    /// GNU error.c get_name_for_error: the diagnostic prolog name is
    /// the file of the code CURRENTLY EXECUTING — BASH_SOURCE[0], the
    /// innermost source frame (a function's definition file, a sourced
    /// file) — not the top-level script name. Pairing the innermost
    /// frame's line (__RUBASH_CURRENT_LINE already tracks it) with
    /// __RUBASH_SCRIPT_NAME attributed the right line to the wrong
    /// file (rubash#2212: a nounset error inside a function defined in
    /// a sourced fixture reported the outer script's name with the
    /// fixture's line). Falls back to the script name when the
    /// composed view has no usable frame (the -c face).
    pub(super) fn current_error_file_name(&self) -> Option<String> {
        self.current_error_file_name_cow()
            .map(std::borrow::Cow::into_owned)
    }

    /// `current_error_file_name` without cloning the name, for callers
    /// that only compare it (rubash#3232 R2 per-command file stamp).
    pub(super) fn current_error_file_name_cow(&self) -> Option<std::borrow::Cow<'_, str>> {
        self.bash_source_first_value()
            .filter(|name| !name.is_empty())
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_SCRIPT_NAME")
                    .map(|name| std::borrow::Cow::Borrowed(name.as_str()))
            })
    }

    /// GNU error.c:88-120 get_name_for_error, the one name every
    /// diagnostic prolog in this family reports under: BASH_SOURCE[0]
    /// when the innermost frame names one, else dollar_vars[0] ($0)
    /// VERBATIM, else base_pathname(shell_name), else "bash". The
    /// prefix builders below used to hardcode the literal "bash" in
    /// every arm that lacked a script name, so a shell invoked under
    /// any other name (a renamed binary, a host embedding the engine)
    /// still reported itself as `bash:` (rubash#2714; owner decision
    /// D1, 2026-11-04: the prolog follows argv[0]). The $0 step reads
    /// the raw name keys in script_name_value_from_env's order but
    /// WITHOUT that accessor's "rubash" brand default — GNU's chain
    /// has no brand fallback, it ends at base_pathname(shell_name)
    /// and the literal "bash".
    pub(in crate::executor) fn error_report_name(&self) -> String {
        self.error_report_name_with_file(&self.current_error_file_name())
    }

    /// `error_report_name` with the error file name already composed
    /// (the caller may hold it — `diagnostic_prolog` feeds both of its
    /// fields from one composition).
    fn error_report_name_with_file(&self, file_name: &Option<String>) -> String {
        if let Some(name) = file_name.as_ref().filter(|name| !name.is_empty()) {
            return name.clone();
        }
        // rubash#3355: GNU error.c:90-120 get_name_for_error stops at
        // dollar_vars[0] itself — it is always a non-NULL string, so a
        // present-but-empty $0 (empty argv[0]) IS the verdict and the
        // chain must NOT fall through to base_pathname(shell_name) or
        // PROGRAM. These three keys are the $0 carriers in
        // script_name_value_from_env's order, which already reads them
        // presence-based; test presence here, not non-emptiness.
        for key in [
            "BASH_ARGV0",
            "__RUBASH_ARGV0_AFTER_UNSET",
            "__RUBASH_TOP_LEVEL_NAME",
        ] {
            if let Some(value) = self.shell_state.env_vars.get(key) {
                return value.clone();
            }
        }
        Self::interactive_shell_basename(&self.shell_state.env_vars)
    }

    /// Whether `shopt -s gnu_errfmt` is active (GNU error.c:71
    /// `gnu_error_format`, bound in builtins/shopt.def:226). It gates the
    /// ` line N` segment of the error_prolog/parser_error families
    /// (report_error, internal_error, internal_warning, parser_error) to
    /// the bare `:N` form. The builtin_error family
    /// (builtins/common.c:83-110 builtin_error_prolog) never gates.
    pub(crate) fn gnu_error_format_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "gnu_errfmt")
    }

    /// Gated `head: line N: ` vs `head:N: ` shared by the
    /// error_prolog/parser_error families (GNU error.c:83
    /// `gnu_error_format ? "" : _(" line ")`).
    fn gnu_error_line(&self, head: &str, line: usize) -> String {
        if self.gnu_error_format_enabled() {
            format!("{head}:{line}: ")
        } else {
            format!("{head}: line {line}: ")
        }
    }

    /// GNU error.c:75-86 error_prolog (report_error, internal_error,
    /// internal_warning): same branches as diagnostic_prefix, but the line
    /// segment honors gnu_errfmt (`script:2: `, `bash:1: `). Callers are the
    /// error_prolog family only — command-not-found, arithmetic evalerror,
    /// redirection_error, completion-function lookup, wait's pid error.
    /// Builtin errors (builtin_error_prolog, no gate) keep
    /// diagnostic_prefix().
    pub fn error_prefix(&self) -> String {
        if self.invocation_interactive() {
            // Interactive: no line segment in either family (error.c:80).
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }

        let line = self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE");
        let script = self.current_error_file_name();
        match (script.as_deref(), line) {
            (Some(script), Some(line)) => {
                let line: usize = line.parse().unwrap_or(1);
                self.gnu_error_line(script, line)
            }
            (None, Some(line)) => {
                let line: usize = line.parse().unwrap_or(1);
                self.gnu_error_line(&self.error_report_name(), line)
            }
            _ => format!("{}: ", self.error_report_name()),
        }
    }

    /// GNU error.c error_prolog with the line suppressed — the
    /// sys_error family. sys_error (error.c) is the one reporter
    /// built on error_prolog(0): its prolog is the error name alone,
    /// never a line segment, in script or interactive context alike.
    /// The shell_execve bad-interpreter refusal reports through it
    /// (execute_cmd.c:6184), while its sibling classifications use
    /// internal_error / file_error (error_prolog(1)) and keep the
    /// line (rubash#2755).
    pub fn sys_error_prefix(&self) -> String {
        if self.invocation_interactive() {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        format!("{}: ", self.error_report_name())
    }

    /// Parser/syntax-error diagnostic prefix. GNU parser_error (error.c:300-316)
    /// appends yy_input_name() — the input stream name — when it differs from
    /// get_name_for_error(). For `bash -c` the stream name is "-c", producing
    /// "bash: -c: line N:". For script files the stream name equals the script
    /// name, so no extra segment appears.
    /// rubash#1161: whether the input currently being parsed/executed is
    /// a sourced FILE (the `.` builtin's dynamic extent) rather than the
    /// invocation's own stream. `__RUBASH_IN_SOURCE` is the engine's
    /// sourcelevel marker (set by execute_source_with_args);
    /// source_nest_depth is its counter twin.
    pub(in crate::executor) fn in_source_context(&self) -> bool {
        self.source_nest_depth > 0
            || self
                .shell_state
                .env_vars
                .get("__RUBASH_IN_SOURCE")
                .map(String::as_str)
                == Some("1")
    }

    pub(crate) fn parser_diagnostic_prefix(&self) -> String {
        // rubash#2734: GNU parser_error's first branch (error.c:308-309):
        // while the `interactive` global is set, the prolog is the error
        // name alone — no input-name segment, no line segment — and the
        // name is base_pathname (shell_name) (error.c:110-111).
        // `__RUBASH_INTERACTIVE_FLAG_OFF` is this engine's encoding of
        // GNU's zeroed `interactive` (the -i script route, startup and
        // sourced files, and PROMPT_COMMAND all run with it set), so
        // those routes fall through to the file/-c forms below; only
        // current interactive input (piped -i, -i -c, the reader) takes
        // this branch. The EVAL/TRAP/source context arms keep their
        // existing order below it.
        if self.invocation_interactive() && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
        {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        let is_c = self.shell_state.env_vars.contains_key("__RUBASH_IS_C");
        if let (Some(script), Some(line)) = (
            self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME"),
            self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"),
        ) {
            if self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_EVAL_CONTEXT")
            {
                return format!("{script}: eval: line {line}: ");
            }
            // rubash#1161: while a FILE is being sourced, GNU's
            // yy_input_name() is that file (error.c:300-316) — the `-c`
            // stream name belongs only to the command string itself.
            // A sourced file under a `-c` invocation (every startup
            // rc/profile under `niu -i -c`, or `. file` inside `-c`)
            // therefore reports `{file}: line N:`, never
            // `{file}: -c: line N:`.
            if is_c && !self.in_source_context() {
                return format!("{script}: -c: line {line}: ");
            }
            if self.in_source_context() && self.invocation_interactive() {
                // Interactive + sourced file: shell name prolog plus the
                // file as input name (see parser_diagnostic_prefix_for_line).
                return format!(
                    "{}: {script}: line {line}: ",
                    Self::interactive_shell_basename(&self.shell_state.env_vars)
                );
            }
            return format!("{script}: line {line}: ");
        }
        if is_c {
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                return format!("{script}: -c: line 1: ");
            }
            return format!("{}: -c: line 1: ", self.error_report_name());
        }

        format!("{}: ", self.error_report_name())
    }

    /// GNU error.c:300-316 parser_error gated twin of
    /// parser_diagnostic_prefix: the ` line N` segment honors gnu_errfmt
    /// (`script:2: `, `script: -c:2: `, `script: eval:2: `).
    pub(crate) fn parser_error_prefix(&self) -> String {
        // rubash#2734: parser_error's interactive first branch
        // (error.c:308-309) — see parser_diagnostic_prefix. Current
        // interactive input reports the shell basename alone.
        if self.invocation_interactive() && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
        {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        let is_c = self.shell_state.env_vars.contains_key("__RUBASH_IS_C");
        if let (Some(script), Some(line)) = (
            self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME"),
            self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"),
        ) {
            let line: usize = line.parse().unwrap_or(1);
            if self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_EVAL_CONTEXT")
            {
                return self.gnu_error_line(&format!("{script}: eval"), line);
            }
            // rubash#1161: sourced-file input suppresses the `-c`
            // segment, as in parser_diagnostic_prefix.
            if is_c && !self.in_source_context() {
                return self.gnu_error_line(&format!("{script}: -c"), line);
            }
            if self.in_source_context() && self.invocation_interactive() {
                return self.gnu_error_line(
                    &format!(
                        "{}: {script}",
                        Self::interactive_shell_basename(&self.shell_state.env_vars)
                    ),
                    line,
                );
            }
            return self.gnu_error_line(script, line);
        }
        if is_c {
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                return self.gnu_error_line(&format!("{script}: -c"), 1);
            }
            return self.gnu_error_line(&format!("{}: -c", self.error_report_name()), 1);
        }

        format!("{}: ", self.error_report_name())
    }

    /// GNU parser_error (error.c:300-316) with yy_input_name() ==
    /// "command substitution" (parse_and_execute's `whom`, subst.c:7413):
    /// `script: command substitution: line N: `. The comsub parse inherits
    /// the outer line_number (evalstring.c push_stream(0)), so `line` is the
    /// script line where the substitution's input ran out.
    /// GNU error.c sys_error prolog: get_name_for_error() with NO line
    /// segment — `script: ` in script mode, the shell basename when
    /// interactive, `bash: ` otherwise. redir.c:1291 add_undo_redirect's
    /// "redirection error: cannot duplicate fd" sys_error reports through
    /// this shape (verified vs WSL GNU 5.3.0: `script: redirection error:
    /// cannot duplicate fd: Bad file descriptor`).
    pub(in crate::executor) fn script_name_prefix(&self) -> String {
        if self.invocation_interactive() {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        // rubash#3035: the name is the diagnostic frame's file
        // (error_report_name starts from the composed BASH_SOURCE[0]),
        // not the top-level __RUBASH_SCRIPT_NAME — inside a function
        // defined in a sourced file these execution-time diagnostics
        // name the definition file, exactly like the builtin_error
        // family. At top level and during source the two agree.
        format!("{}: ", self.error_report_name())
    }
    /// GNU error.c:300-316 parser_error gated twin of comsub_eof_diagnostic:
    /// `script: command substitution:2: ` under gnu_errfmt.
    pub(in crate::executor) fn comsub_eof_error_diagnostic(&self, line: usize) -> String {
        if self.invocation_interactive() {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        let name = self
            .shell_state
            .env_vars
            .get("__RUBASH_SCRIPT_NAME")
            .cloned()
            .unwrap_or_else(|| self.error_report_name());
        self.gnu_error_line(&format!("{name}: command substitution"), line)
    }

    pub fn diagnostic_prefix_for_line(&self, line: usize) -> String {
        if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            return format!("{script}: line {line}: ");
        }

        format!("{}: ", self.error_report_name())
    }

    /// The error_prolog prefix for a failure opening `cmd`'s own
    /// redirections: the ambient line for a compound in the ambient
    /// class (see command_text::compound_redirect_error_is_ambient —
    /// do_redirections precedes the line stamp, execute_cmd.c:854),
    /// the ordinary funnel-stamped prefix otherwise (rubash#3183).
    pub(in crate::executor) fn compound_redirect_error_prefix(
        &self,
        cmd: &crate::parser::CommandNode,
    ) -> String {
        if super::super::command_text::compound_redirect_error_is_ambient(cmd) {
            if let Some(line) = self.ambient_line.get().or(cmd.end_line).or(cmd.line) {
                return self.error_prefix_at_line(line);
            }
        }
        if super::super::command_text::redirect_error_uses_completion_line(cmd) {
            if let Some(line) = super::super::command_text::redirect_error_completion_line(cmd) {
                return self.error_prefix_at_line(line);
            }
        }
        self.error_prefix()
    }

    /// `error_prefix` with the line forced to a caller-supplied value:
    /// same name resolution and gnu_errfmt handling, for reporters
    /// whose diagnostic line is not the funnel-stamped CURRENT_LINE
    /// (a compound's own redirect errors report the AMBIENT line —
    /// execute_cmd.c:854 do_redirections runs before the command's own
    /// line stamp, rubash#3183). Unlike error_prefix_for_line this
    /// keeps the line segment in the no-script-name (-c / API) form,
    /// exactly like error_prefix itself.
    pub(in crate::executor) fn error_prefix_at_line(&self, line: usize) -> String {
        if self.invocation_interactive() {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        match self.current_error_file_name() {
            Some(script) => self.gnu_error_line(&script, line),
            None => self.gnu_error_line(&self.error_report_name(), line),
        }
    }

    /// error_prolog-family (report_error/internal_error/internal_warning)
    /// twin of diagnostic_prefix_for_line: `script:2: ` under gnu_errfmt.
    pub fn error_prefix_for_line(&self, line: usize) -> String {
        if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            return self.gnu_error_line(script, line);
        }

        format!("{}: ", self.error_report_name())
    }

    /// Parser/syntax-error diagnostic prefix for a specific line. Like
    /// parser_diagnostic_prefix but for a caller-supplied line number.
    pub fn parser_diagnostic_prefix_for_line(&self, line: usize) -> String {
        // rubash#2734: parser_error's interactive first branch
        // (error.c:308-309) — see parser_diagnostic_prefix. Current
        // interactive input reports the shell basename alone, ahead
        // of the EVAL/source context arms below.
        if self.invocation_interactive() && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
        {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        let is_c = self.shell_state.env_vars.contains_key("__RUBASH_IS_C");
        // error.c yy_input_name: inside `eval` the input stream name is
        // "eval" and overrides the -c tag (`bash: eval: line N:`).
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_EVAL_CONTEXT")
        {
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                return format!("{script}: eval: line {line}: ");
            }
            return format!("{}: eval: line {line}: ", self.error_report_name());
        }
        if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            // rubash#1161: sourced file input suppresses the `-c`
            // segment, exactly as in parser_diagnostic_prefix.
            if is_c && !self.in_source_context() {
                return format!("{script}: -c: line {line}: ");
            }
            if self.in_source_context() && self.invocation_interactive() {
                // GNU error.c parser_error in an interactive shell: the
                // prolog name is the shell name (get_name_for_error) and
                // the sourced file rides as yy_input_name —
                // `bash: FILE: line N:` for startup rc/profile errors.
                return format!(
                    "{}: {script}: line {line}: ",
                    Self::interactive_shell_basename(&self.shell_state.env_vars)
                );
            }
            return format!("{script}: line {line}: ");
        }
        if is_c {
            return format!("{}: -c: line {line}: ", self.error_report_name());
        }

        format!("{}: ", self.error_report_name())
    }

    /// GNU error.c:300-316 parser_error gated twin of
    /// parser_diagnostic_prefix_for_line (`script:2: `,
    /// `script: eval:2: `, `bash: -c:2: ` under gnu_errfmt).
    pub fn parser_error_prefix_for_line(&self, line: usize) -> String {
        // rubash#2734: parser_error's interactive first branch
        // (error.c:308-309) — see parser_diagnostic_prefix. Current
        // interactive input reports the shell basename alone, ahead
        // of the TRAP/EVAL context arms below.
        if self.invocation_interactive() && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
        {
            return format!(
                "{}: ",
                Self::interactive_shell_basename(&self.shell_state.env_vars)
            );
        }
        let is_c = self.shell_state.env_vars.contains_key("__RUBASH_IS_C");
        // GNU trap.c:496: a trap action parses under the input name
        // "trap" ("interrupt trap" for SIGINT), which parser_error
        // (error.c:300-316) appends like the eval name below
        // (rubash#1351).
        if let Some(context) = self.shell_state.env_vars.get("__RUBASH_TRAP_CONTEXT") {
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                return self.gnu_error_line(&format!("{script}: {context}"), line);
            }
            return self.gnu_error_line(&format!("{}: {context}", self.error_report_name()), line);
        }
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_EVAL_CONTEXT")
        {
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                return self.gnu_error_line(&format!("{script}: eval"), line);
            }
            return self.gnu_error_line(&format!("{}: eval", self.error_report_name()), line);
        }
        if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            // rubash#1161: same yy_input_name rule as
            // parser_diagnostic_prefix_for_line — a sourced file's input
            // name replaces the `-c` stream tag, and in an interactive
            // shell the file rides behind the shell-name prolog.
            if is_c && !self.in_source_context() {
                return self.gnu_error_line(&format!("{script}: -c"), line);
            }
            if self.in_source_context() && self.invocation_interactive() {
                return self.gnu_error_line(
                    &format!(
                        "{}: {script}",
                        Self::interactive_shell_basename(&self.shell_state.env_vars)
                    ),
                    line,
                );
            }
            return self.gnu_error_line(script, line);
        }
        if is_c {
            return self.gnu_error_line(&format!("{}: -c", self.error_report_name()), line);
        }

        format!("{}: ", self.error_report_name())
    }

    pub(in crate::executor) fn report_unterminated_heredoc(&self, cmd: &CommandNode) {
        // GNU parse.y:3130/make_cmd.c:627: `lineno` is the parser's
        // line_number when gather_here_documents ran make_here_document —
        // the physical line where the command's logical line ended (advanced
        // by any earlier heredoc bodies of the same command), not the `<<`
        // line. internal_warning's prefix uses line_number after the body
        // scan. Prefer the lexer's physical end line: with an unquoted
        // delimiter GNU joins `\<newline>` pairs while collecting
        // (parse.y read_a_line via read_secondary_line), so the stored body
        // can hold fewer newlines than the physical lines consumed
        // (rubash#1028); only fall back to gather + stored lines.
        let gather_line = cmd.heredoc_gather_line.or(cmd.line).unwrap_or(1);
        let body_lines = cmd
            .heredoc
            .as_deref()
            .map(unterminated_heredoc_body_line_count)
            .unwrap_or(0);
        let warning_line = cmd
            .heredoc_end_line
            .unwrap_or_else(|| gather_line + body_lines);
        let delimiter = cmd.heredoc_delimiter.as_deref().unwrap_or("");
        self.write_diagnostic_fd2(
            format!(
                "{}warning: here-document at line {gather_line} delimited by end-of-file (wanted `{delimiter}')\n",
                self.error_prefix_for_line(warning_line)
            )
            .as_bytes(),
        );
    }

    /// Report a here-document whose delimiter was found but not on a line by
    /// itself (e.g. `EOF)` inside a command substitution).  GNU make_cmd.c:606-627
    /// sets `full_line = 0` via the PST_EOFTOKEN backwards-compat path and
    /// issues the same warning as a truly unterminated heredoc.  The prefix
    /// line is the delimiter line (start_line + body_lines + 1), and "at line
    /// N" is the heredoc start line.
    pub(in crate::executor) fn report_warned_heredoc(&self, cmd: &CommandNode) {
        let gather_line = cmd.heredoc_gather_line.or(cmd.line).unwrap_or(1);
        let body_lines = cmd
            .heredoc
            .as_deref()
            .map(unterminated_heredoc_body_line_count)
            .unwrap_or(0);
        // The physical end line is the delimiter line itself (see
        // report_unterminated_heredoc for the `\<newline>`-join rationale,
        // rubash#1028).
        let delimiter_line = cmd
            .heredoc_end_line
            .unwrap_or_else(|| gather_line + body_lines + 1);
        let delimiter = cmd.heredoc_delimiter.as_deref().unwrap_or("");
        self.write_diagnostic_fd2(
            format!(
                "{}warning: here-document at line {gather_line} delimited by end-of-file (wanted `{delimiter}')\n",
                self.error_prefix_for_line(delimiter_line)
            )
            .as_bytes(),
        );
    }

    /// Report an unclosed `$(` that ran to end of input. GNU make_cmd.c
    /// gather_here_documents scans heredoc headers inside the comsub text
    /// first (each unterminated body warns at the last input line, with
    /// "at line N" = the header's script line); parse.y:6883-6896 then issues
    /// `unexpected EOF while looking for matching ')'` at the parser's
    /// line_number — the line after the last physical input line.
    /// `raw` is the token text starting at `start_line` that contains the
    /// unclosed `$(` and everything it swallowed.
    pub(in crate::executor) fn report_unclosed_comsub_eof(&self, raw: &str, start_line: usize) {
        // Locate the last `$(` whose tail never closes — its text is the
        // comsub body GNU's nested parse consumed.
        let bytes = raw.as_bytes();
        let mut innermost: Option<(usize, &str)> = None;
        for (idx, window) in bytes.windows(2).enumerate() {
            if window == b"$("
                && (idx == 0 || bytes[idx - 1] != b'\\')
                && crate::lexer::has_unclosed_command_substitution(&raw[idx..])
            {
                innermost = Some((idx, &raw[idx + 2..]));
            }
        }
        let last_line = start_line + raw.matches('\n').count();
        if let Some((idx, content)) = innermost {
            let content_line = start_line + raw[..idx].matches('\n').count();
            // Replay the gather: track pending headers and consumed
            // delimiter lines; whatever is still open at EOF warns.
            let mut pending: Vec<(String, usize)> = Vec::new();
            for (line_no, line) in (content_line..).zip(content.split('\n')) {
                if let Some((delim, _)) = pending.first().cloned() {
                    if line == delim {
                        pending.remove(0);
                    }
                } else {
                    let (headers, _) = crate::lexer::scan_line_for_comsub_heredoc_headers(line);
                    for header in headers {
                        pending.push((header.delimiter, line_no));
                    }
                }
            }
            for (delim, at_line) in pending {
                self.write_diagnostic_fd2(
                    format!(
                        "{}warning: here-document at line {at_line} delimited by end-of-file (wanted `{delim}')\n",
                        self.error_prefix_for_line(last_line)
                    )
                    .as_bytes(),
                );
            }
        }
        self.write_diagnostic_fd2(
            format!(
                "{}unexpected EOF while looking for matching `)'\n",
                self.parser_error_prefix_for_line(last_line + 1)
            )
            .as_bytes(),
        );
        self.record_run_diagnostic(
            "unexpected EOF while looking for matching `)'".to_string(),
            Some(last_line + 1),
        );
    }

    pub(in crate::executor) fn report_unterminated_subshell_heredoc(&self, cmd: &CommandNode) {
        self.report_unterminated_heredoc(cmd);
        let start_line = cmd.line.unwrap_or(1);
        let body_lines = cmd
            .heredoc
            .as_deref()
            .map(unterminated_heredoc_body_line_count)
            .unwrap_or(0);
        let warning_line = cmd
            .heredoc_end_line
            .unwrap_or_else(|| cmd.heredoc_gather_line.or(cmd.line).unwrap_or(1) + body_lines);
        let syntax_line = warning_line + 1;
        self.write_diagnostic_fd2(
            format!(
                "{}syntax error: unexpected end of file from `(' command on line {start_line}\n",
                self.parser_error_prefix_for_line(syntax_line)
            )
            .as_bytes(),
        );
        self.record_run_diagnostic(
            format!("syntax error: unexpected end of file from `(' command on line {start_line}"),
            Some(syntax_line),
        );
    }
}
