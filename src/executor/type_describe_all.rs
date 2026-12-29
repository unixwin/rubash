use super::{describe_display_bytes, write_describe_line};
use crate::executor::*;

impl Executor {
    pub(in crate::executor) fn describe_name_all_with_io<W>(
        &self,
        name: &str,
        mode: TypeDescribeMode,
        force_path: bool,
        skip_functions: bool,
        stdout: &mut W,
    ) -> Result<bool, ExecuteError>
    where
        W: Write,
    {
        // Folded like describe_name_with_io (rubash#3076).
        // rubash#3372 face 3: the name's byte spelling (see above).
        let name_bytes =
            crate::executor::substitution_metadata::transport_name_spelling_bytes(name);
        let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
        let name = folded_name.as_str();
        let mut found = false;

        // GNU type.def describe_command: with CDESC_ALL the alias/keyword/
        // function/builtin blocks run whenever !CDESC_FORCE_PATH, regardless
        // of CDESC_PATH_ONLY. Under `type -ap` they print nothing (the
        // PATH_ONLY arm is silent) but still set found=1, so the overall
        // exit status stays 0 even when no disk file matches.
        if !force_path {
            if self.alias_expansion_enabled() {
                if let Some(alias) = self.shell_state.aliases.get(name) {
                    match mode {
                        TypeDescribeMode::Verbose => {
                            write_describe_line(
                                stdout,
                                &[
                                    &name_bytes,
                                    b" is aliased to `",
                                    alias.value.as_bytes(),
                                    b"'",
                                ],
                            )?;
                        }
                        TypeDescribeMode::Reusable => write_describe_line(
                            stdout,
                            &[b"alias ", &name_bytes, b"='", alias.value.as_bytes(), b"'"],
                        )?,
                        TypeDescribeMode::TypeOnly => writeln!(stdout, "alias")?,
                        TypeDescribeMode::PathOnly => {}
                    }
                    found = true;
                }
            }

            // type -a (all != 0): describe_command keeps scanning after each
            // match. Order: keyword, posix special builtin (which then
            // suppresses the duplicate plain-builtin block via skipbuiltin),
            // function, builtin.
            let mut skip_builtin = false;
            if is_shell_keyword(name) {
                match mode {
                    TypeDescribeMode::Verbose => {
                        write_describe_line(stdout, &[&name_bytes, b" is a shell keyword"])?
                    }
                    TypeDescribeMode::Reusable => write_describe_line(stdout, &[&name_bytes])?,
                    TypeDescribeMode::TypeOnly => writeln!(stdout, "keyword")?,
                    TypeDescribeMode::PathOnly => {}
                }
                found = true;
            }

            if self.posix_mode_enabled()
                && self.is_enabled_shell_builtin_name(name)
                && super::command_registry::is_special_builtin(name)
            {
                match mode {
                    TypeDescribeMode::Verbose => {
                        write_describe_line(stdout, &[&name_bytes, b" is a special shell builtin"])?
                    }
                    TypeDescribeMode::Reusable => write_describe_line(stdout, &[&name_bytes])?,
                    TypeDescribeMode::TypeOnly => writeln!(stdout, "builtin")?,
                    TypeDescribeMode::PathOnly => {}
                }
                skip_builtin = true;
                found = true;
            }

            if !skip_functions {
                if let Some(body) = self.shell_state.functions.get(name) {
                    match mode {
                        TypeDescribeMode::Verbose => {
                            // rubash#3372 face 3 residual: the function
                            // definition prints through the AST text
                            // (still folded); only the bare-name lines
                            // below take the byte spelling.
                            self.write_function_description(name, &body.commands, stdout)?
                        }
                        TypeDescribeMode::Reusable => write_describe_line(stdout, &[&name_bytes])?,
                        TypeDescribeMode::TypeOnly => writeln!(stdout, "function")?,
                        TypeDescribeMode::PathOnly => {}
                    }
                    found = true;
                }
            }

            if !skip_builtin && self.is_enabled_shell_builtin_name(name) {
                match mode {
                    TypeDescribeMode::Verbose => {
                        write_describe_line(stdout, &[&name_bytes, b" is a shell builtin"])?
                    }
                    TypeDescribeMode::Reusable => write_describe_line(stdout, &[&name_bytes])?,
                    TypeDescribeMode::TypeOnly => writeln!(stdout, "builtin")?,
                    TypeDescribeMode::PathOnly => {}
                }
                found = true;
            }

            // #2036 S2 disclosure as adjudicated by #2514 (see
            // describe_emulated_claim_with_io): on the Windows face the
            // claim line takes the builtin line's position and the PATH
            // enumeration below still runs, as it does for builtins;
            // off Windows there is no claim line and the enumeration is
            // the whole file answer, exactly as GNU's describe_command
            // prints it.
            if self.describe_emulated_claim_with_io(name, mode, stdout)? {
                found = true;
            }
        }

        for path in self.command_paths(name, force_path) {
            // Same verbatim rule as describe_name_with_io (A3-R58B):
            // slash-bearing names display as given, not absolutized.
            let display: &str = if name.contains('/') { name } else { &path };
            // rubash#3372 face 3: the display's byte spelling — the
            // resolved path prints its raw bytes, not the folded
            // string's UTF-8 re-encoding.
            let display_bytes = describe_display_bytes(display, name, &name_bytes);
            match mode {
                TypeDescribeMode::Verbose => {
                    // GNU type.def: the `is hashed (...)` wording lives only
                    // in the phash_search SHORTDESC branch, which CDESC_ALL
                    // never reaches (`all == 0 || CDESC_FORCE_PATH` guard, and
                    // -P clears CDESC_SHORTDESC). `type -a` always prints the
                    // plain `name is path` form.
                    write_describe_line(stdout, &[&name_bytes, b" is ", &display_bytes])?;
                }
                TypeDescribeMode::Reusable | TypeDescribeMode::PathOnly => {
                    write_describe_line(stdout, &[&display_bytes])?
                }
                TypeDescribeMode::TypeOnly => writeln!(stdout, "file")?,
            }
            found = true;
        }

        Ok(found)
    }
}
