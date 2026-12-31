//! Option-parsing and operand-validation phase of the `read` builtin.
//!
//! Extracted verbatim from `src/executor/read_builtin.rs` (`rubash#4208`).

use super::helpers::*;
use super::{is_valid_read_name, READ_USAGE};
use crate::executor::*;

pub(super) struct ParsedReadOptions {
    pub(super) array_name: Option<String>,
    pub(super) delimiter: char,
    pub(super) char_limit: Option<usize>,
    pub(super) exact_char_limit: bool,
    pub(super) raw: bool,
    pub(super) scalar_names: Vec<String>,
    pub(super) scalar_field_count: usize,
    pub(super) invalid_name: bool,
    pub(super) invalid_array_name: Option<String>,
    pub(super) prompt: Option<String>,
    pub(super) initial_text: Option<String>,
    pub(super) read_fd: Option<u32>,
    pub(super) timeout_zero: bool,
    pub(super) timeout_secs: Option<f64>,
}

impl Executor {
    pub(super) fn parse_read_options(
        &mut self,
        cmd: &CommandNode,
        stderr: &mut Vec<u8>,
    ) -> Result<ParsedReadOptions, i32> {
        let mut array_name = None;
        let mut delimiter = '\n';
        // rubash#3944: a fresh `read` clears the `-d` word byte; only an
        // option word this parse accepts re-arms it.
        self.read_delim_word_byte = None;
        let mut char_limit = None;
        let mut exact_char_limit = false;
        let mut raw = false;
        let mut scalar_names = Vec::new();
        let mut scalar_field_count = 0usize;
        let mut invalid_name = false;
        // rubash#1301: an invalid -a argument is recorded here, not
        // reported inline — GNU read.def validates the plain names
        // first and the -a argument only after all of them pass.
        let mut invalid_array_name: Option<String> = None;
        // Whether a plain (non-option) name word has been scanned yet.
        // GNU's option phase ends at the first plain name; an option
        // letter after it is a NAME, not an option (see the -a arms).
        let mut seen_plain_name = false;
        let mut stop_scalar_names = false;
        let mut prompt: Option<String> = None;
        let mut initial_text: Option<String> = None;
        let mut read_fd: Option<u32> = None;
        let mut timeout_zero = false;
        // GNU read.def:302-351/443-458: the -t operand is a floating-point
        // second count (have_timeout); TMOUT supplies the default when -t
        // is absent.
        let mut timeout_secs: Option<f64> = None;
        let mut index = 1;
        while index < cmd.words.len() {
            match cmd.words[index].as_str() {
                "--" => {
                    index += 1;
                    while index < cmd.words.len() {
                        if stop_scalar_names {
                            index += 1;
                            continue;
                        }

                        if is_valid_read_name(
                            &cmd.words[index],
                            self.word_is_arrayref(cmd, index),
                            &self.shell_state.env_vars,
                        ) {
                            scalar_names.push(
                                crate::builtins::arrayref::take_arrayref_flag(&cmd.words[index])
                                    .1
                                    .to_string(),
                            );

                            scalar_field_count += 1;
                        } else {
                            report_read_invalid_identifier(
                                stderr,
                                &self.diagnostic_prefix(),
                                &cmd.words[index],
                            );
                            invalid_name = true;
                            scalar_field_count += 1;
                            stop_scalar_names = true;
                        }
                        index += 1;
                    }
                }
                "-a" => {
                    let Some(name) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -a: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                "-ar" | "-ra" => {
                    raw = true;
                    let Some(name) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if word.starts_with("-ra") && word.len() > 3 => {
                    raw = true;
                    let name = &word[3..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-rsa" | "-sra" => {
                    raw = true;
                    let Some(name) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if (word.starts_with("-rsa") || word.starts_with("-sra"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let name = &word[4..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-ersa" | "-esra" | "-resa" | "-rsea" | "-sera" | "-srea" => {
                    raw = true;
                    let Some(name) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if (word.starts_with("-ersa")
                    || word.starts_with("-esra")
                    || word.starts_with("-resa")
                    || word.starts_with("-rsea")
                    || word.starts_with("-sera")
                    || word.starts_with("-srea"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    let name = &word[5..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-sa" => {
                    let Some(name) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -sa: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if word.starts_with("-sa") && word.len() > 3 => {
                    let name = &word[3..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-ea" => {
                    let Some(name) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -ea: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if word.starts_with("-ea") && word.len() > 3 => {
                    let name = &word[3..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-rea" | "-era" => {
                    raw = true;
                    let Some(name) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 2;
                }
                word if (word.starts_with("-rea") || word.starts_with("-era"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let name = &word[4..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                word if word.starts_with("-a") && word.len() > 2 => {
                    let name = &word[2..];
                    if is_shell_name(name) {
                        array_name = Some(
                            crate::builtins::arrayref::take_arrayref_flag(name)
                                .1
                                .to_string(),
                        );
                        invalid_array_name = None;
                    } else {
                        // rubash#1301: deferred — reported after the
                        // plain names, only if they all pass (see the
                        // post-parse validation below).
                        if seen_plain_name {
                            // An option letter after the first plain name is a
                            // name in GNU (the option phase has ended), so its
                            // invalid argument folds into the plain-name failure
                            // instead of the deferred -a path.
                            invalid_name = true;
                            stop_scalar_names = true;
                        } else {
                            invalid_array_name = Some(name.to_string());
                        }
                        array_name = None;
                    }
                    index += 1;
                }
                "-d" => {
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                "-n" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                "-N" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                "-u" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -u: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                "-i" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(next_word.clone());
                    index += 2;
                }
                "-t" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -t: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                "-p" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                "-e" => {
                    index += 1;
                }
                // GNU read.def:326-328: `-E` ALSO sets edit (with bash's
                // completion flavor, use_bash_completion) — it is not an
                // inverse of `-e`. Both arm the line editor (rubash#2339);
                // the flag itself is derived from the option words below
                // beside `silent`, because the combined-option arms
                // consume these letters without tracking them.
                "-E" => {
                    index += 1;
                }
                "-r" => {
                    raw = true;
                    index += 1;
                }
                "-s" => {
                    index += 1;
                }
                "-sn" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if word.starts_with("-sn") && word.len() > 3 => {
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-sN" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if word.starts_with("-sN") && word.len() > 3 => {
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-en" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if word.starts_with("-en") && word.len() > 3 => {
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-ren" | "-ern" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if (word.starts_with("-ren") || word.starts_with("-ern"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    char_limit = match read_char_limit_argument(Some(&word[4..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-eN" => {
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if word.starts_with("-eN") && word.len() > 3 => {
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-reN" | "-erN" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if (word.starts_with("-reN") || word.starts_with("-erN"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    char_limit = match read_char_limit_argument(Some(&word[4..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-sp" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if word.starts_with("-sp") && word.len() > 3 => {
                    prompt = Some(word[3..].to_string());
                    index += 1;
                }
                "-ep" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if word.starts_with("-ep") && word.len() > 3 => {
                    prompt = Some(word[3..].to_string());
                    index += 1;
                }
                "-rep" | "-erp" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-rep") || word.starts_with("-erp"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    prompt = Some(word[4..].to_string());
                    index += 1;
                }
                "-ersp" | "-esrp" | "-resp" | "-rsep" | "-serp" | "-srep" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-ersp")
                    || word.starts_with("-esrp")
                    || word.starts_with("-resp")
                    || word.starts_with("-rsep")
                    || word.starts_with("-serp")
                    || word.starts_with("-srep"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    prompt = Some(word[5..].to_string());
                    index += 1;
                }
                "-ei" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(next_word.clone());
                    index += 2;
                }
                word if word.starts_with("-ei") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-rei" | "-eri" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(next_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-rei") || word.starts_with("-eri"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    initial_text = Some(word[4..].to_string());
                    index += 1;
                }
                "-ersi" | "-esri" | "-resi" | "-rsei" | "-seri" | "-srei" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(next_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-ersi")
                    || word.starts_with("-esri")
                    || word.starts_with("-resi")
                    || word.starts_with("-rsei")
                    || word.starts_with("-seri")
                    || word.starts_with("-srei"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    initial_text = Some(word[5..].to_string());
                    index += 1;
                }
                "-et" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -et: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if word.starts_with("-et") && word.len() > 3 => {
                    let value = &word[3..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                "-ret" | "-ert" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if (word.starts_with("-ret") || word.starts_with("-ert"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                "-eu" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -eu: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if word.starts_with("-eu") && word.len() > 3 => {
                    let value = &word[3..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-reu" | "-eru" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if (word.starts_with("-reu") || word.starts_with("-eru"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-id" => {
                    initial_text = cmd.words.get(index + 1).cloned();
                    index += 2;
                }
                word if word.starts_with("-id") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-di" => {
                    initial_text = cmd.words.get(index + 1).cloned();
                    index += 2;
                }
                word if word.starts_with("-di") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-ie" => {
                    initial_text = cmd.words.get(index + 1).cloned();
                    index += 2;
                }
                word if word.starts_with("-ie") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-si" => {
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(next_word.clone());
                    index += 2;
                }
                word if word.starts_with("-si") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-is" => {
                    initial_text = cmd.words.get(index + 1).cloned();
                    index += 2;
                }
                word if word.starts_with("-is") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-ni" => {
                    char_limit = match read_char_limit_argument(cmd.words.get(index + 1)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {}: invalid character count specification",
                                self.diagnostic_prefix(),
                                word
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    initial_text = cmd.words.get(index + 2).cloned();
                    index += 3;
                }
                word if word.starts_with("-ni") && word.len() > 3 => {
                    if let Ok(limit) = word[3..].parse::<usize>() {
                        char_limit = Some(limit);
                    }
                    index += 1;
                }
                "-in" => {
                    initial_text = cmd.words.get(index + 1).cloned();
                    char_limit = match read_char_limit_argument(cmd.words.get(index + 2)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {}: invalid character count specification",
                                self.diagnostic_prefix(),
                                word
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 3;
                }
                word if word.starts_with("-in") && word.len() > 3 => {
                    initial_text = Some(word[3..].to_string());
                    index += 1;
                }
                "-edi" => {
                    delimiter = cmd
                        .words
                        .get(index + 1)
                        .map(|word| self.read_delimiter_word(word))
                        .unwrap_or('\u{0}');
                    initial_text = cmd.words.get(index + 2).cloned();
                    index += 3;
                }
                word if word.starts_with("-edi") && word.len() > 4 => {
                    delimiter = self.read_delimiter_word(&word[3..]);
                    initial_text = Some(word[4..].to_string());
                    index += 1;
                }
                "-dei" => {
                    delimiter = cmd
                        .words
                        .get(index + 1)
                        .map(|word| self.read_delimiter_word(word))
                        .unwrap_or('\u{0}');
                    initial_text = cmd.words.get(index + 2).cloned();
                    index += 3;
                }
                word if word.starts_with("-dei") && word.len() > 4 => {
                    delimiter = self.read_delimiter_word(&word[3..]);
                    initial_text = Some(word[4..].to_string());
                    index += 1;
                }
                "-ed" => {
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if word.starts_with("-ed") && word.len() > 3 => {
                    delimiter = self.read_delimiter_word(&word[3..]);
                    index += 1;
                }
                "-red" | "-erd" => {
                    raw = true;
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if (word.starts_with("-red") || word.starts_with("-erd"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    delimiter = self.read_delimiter_word(&word[4..]);
                    index += 1;
                }
                "-st" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -st: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if word.starts_with("-st") && word.len() > 3 => {
                    let value = &word[3..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                "-su" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -su: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if word.starts_with("-su") && word.len() > 3 => {
                    let value = &word[3..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-sd" => {
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if word.starts_with("-sd") && word.len() > 3 => {
                    delimiter = self.read_delimiter_word(&word[3..]);
                    index += 1;
                }
                word if word.starts_with('-')
                    && word.len() > 2
                    && word[1..]
                        .chars()
                        .all(|ch| matches!(ch, 'e' | 'E' | 'r' | 's')) =>
                {
                    raw |= word[1..].contains('r');
                    index += 1;
                }
                word if word.starts_with("-d") && word.len() > 2 => {
                    delimiter = self.read_delimiter_word(&word[2..]);
                    index += 1;
                }
                "-rd" => {
                    raw = true;
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if word.starts_with("-rd") && word.len() > 3 => {
                    raw = true;
                    delimiter = self.read_delimiter_word(&word[3..]);
                    index += 1;
                }
                "-rsd" | "-srd" => {
                    raw = true;
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if (word.starts_with("-rsd") || word.starts_with("-srd"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    delimiter = self.read_delimiter_word(&word[4..]);
                    index += 1;
                }
                "-ersd" | "-esrd" | "-resd" | "-rsed" | "-serd" | "-sred" => {
                    raw = true;
                    let Some(delimiter_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'd'));
                    };
                    delimiter = self.read_delimiter_word(delimiter_word);
                    index += 2;
                }
                word if (word.starts_with("-ersd")
                    || word.starts_with("-esrd")
                    || word.starts_with("-resd")
                    || word.starts_with("-rsed")
                    || word.starts_with("-serd")
                    || word.starts_with("-sred"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    delimiter = self.read_delimiter_word(&word[5..]);
                    index += 1;
                }
                "-rsn" | "-srn" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if (word.starts_with("-rsn") || word.starts_with("-srn"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    char_limit = match read_char_limit_argument(Some(value)) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-ersn" | "-esrn" | "-resn" | "-rsen" | "-sern" | "-sren" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if (word.starts_with("-ersn")
                    || word.starts_with("-esrn")
                    || word.starts_with("-resn")
                    || word.starts_with("-rsen")
                    || word.starts_with("-sern")
                    || word.starts_with("-sren"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    let value = &word[5..];
                    char_limit = match read_char_limit_argument(Some(value)) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-rsN" | "-srN" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if (word.starts_with("-rsN") || word.starts_with("-srN"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    char_limit = match read_char_limit_argument(Some(value)) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-ersN" | "-esrN" | "-resN" | "-rseN" | "-serN" | "-sreN" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if (word.starts_with("-ersN")
                    || word.starts_with("-esrN")
                    || word.starts_with("-resN")
                    || word.starts_with("-rseN")
                    || word.starts_with("-serN")
                    || word.starts_with("-sreN"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    let value = &word[5..];
                    char_limit = match read_char_limit_argument(Some(value)) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-rn" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'n'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 2;
                }
                word if word.starts_with("-rn") && word.len() > 3 => {
                    raw = true;
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                "-rN" => {
                    raw = true;
                    let Some(limit_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'N'));
                    };
                    char_limit = match read_char_limit_argument(Some(limit_word)) {
                        Ok(limit) => limit,
                        Err(word) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 2;
                }
                word if word.starts_with("-rN") && word.len() > 3 => {
                    raw = true;
                    char_limit = match read_char_limit_argument(Some(&word[3..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                "-ru" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -ru: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if word.starts_with("-ru") && word.len() > 3 => {
                    raw = true;
                    let value = &word[3..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-rsu" | "-sru" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if (word.starts_with("-rsu") || word.starts_with("-sru"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-ersu" | "-esru" | "-resu" | "-rseu" | "-seru" | "-sreu" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    read_fd = match parse_read_fd(word) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 2;
                }
                word if (word.starts_with("-ersu")
                    || word.starts_with("-esru")
                    || word.starts_with("-resu")
                    || word.starts_with("-rseu")
                    || word.starts_with("-seru")
                    || word.starts_with("-sreu"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    let value = &word[5..];
                    read_fd = match parse_read_fd(value) {
                        Ok(fd) => Some(fd),
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid file descriptor specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    index += 1;
                }
                "-rp" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if word.starts_with("-rp") && word.len() > 3 => {
                    raw = true;
                    prompt = Some(word[3..].to_string());
                    index += 1;
                }
                "-rsp" | "-srp" => {
                    raw = true;
                    let Some(next_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'p'));
                    };
                    prompt = Some(next_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-rsp") || word.starts_with("-srp"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    prompt = Some(word[4..].to_string());
                    index += 1;
                }
                "-ri" => {
                    raw = true;
                    let Some(initial_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(initial_word.clone());
                    index += 2;
                }
                word if word.starts_with("-ri") && word.len() > 3 => {
                    raw = true;
                    index += 1;
                }
                "-rsi" | "-sri" => {
                    raw = true;
                    let Some(initial_word) = cmd.words.get(index + 1) else {
                        return Err(self.read_missing_argument(cmd, stderr, 'i'));
                    };
                    initial_text = Some(initial_word.clone());
                    index += 2;
                }
                word if (word.starts_with("-rsi") || word.starts_with("-sri"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    index += 1;
                }
                "-rst" | "-srt" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if (word.starts_with("-rst") || word.starts_with("-srt"))
                    && word.len() > 4 =>
                {
                    raw = true;
                    let value = &word[4..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                "-erst" | "-esrt" | "-rest" | "-rset" | "-sert" | "-sret" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let option = &cmd.words[index][1..];
                        let _ = writeln!(
                            stderr,
                            "{}read: -{option}: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if (word.starts_with("-erst")
                    || word.starts_with("-esrt")
                    || word.starts_with("-rest")
                    || word.starts_with("-rset")
                    || word.starts_with("-sert")
                    || word.starts_with("-sret"))
                    && word.len() > 5 =>
                {
                    raw = true;
                    let value = &word[5..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                "-rt" => {
                    raw = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        let _ = writeln!(
                            stderr,
                            "{}read: -rt: option requires an argument",
                            self.diagnostic_prefix()
                        );
                        let _ = writeln!(stderr, "{READ_USAGE}");
                        return Err(self.finish_read_error(cmd, &stderr, 2));
                    };
                    match parse_read_timeout(word) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {word}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 2;
                }
                word if word.starts_with("-rt") && word.len() > 3 => {
                    raw = true;
                    let value = &word[3..];
                    match parse_read_timeout(value) {
                        Ok(secs) => {
                            timeout_zero = secs == 0.0;
                            timeout_secs = Some(secs);
                        }
                        Err(()) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid timeout specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    }
                    index += 1;
                }
                word if word.starts_with("-n") && word.len() > 2 => {
                    char_limit = match read_char_limit_argument(Some(&word[2..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = false;
                    index += 1;
                }
                word if word.starts_with("-N") && word.len() > 2 => {
                    char_limit = match read_char_limit_argument(Some(&word[2..])) {
                        Ok(limit) => limit,
                        Err(value) => {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid number",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    };
                    exact_char_limit = true;
                    index += 1;
                }
                word if word.starts_with('-')
                    && matches!(
                        word.as_bytes().get(1).copied(),
                        Some(b'i' | b'n' | b'N' | b't' | b'u')
                    )
                    && word.len() > 2 =>
                {
                    if let Some(value) = word.strip_prefix("-i") {
                        initial_text = Some(value.to_string());
                    } else if let Some(value) = word.strip_prefix("-N") {
                        if let Ok(limit) = value.parse::<usize>() {
                            char_limit = Some(limit);
                            exact_char_limit = true;
                        } else {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid character count specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    } else if let Some(value) = word.strip_prefix("-n") {
                        if let Ok(limit) = value.parse::<usize>() {
                            char_limit = Some(limit);
                        } else {
                            let _ = writeln!(
                                stderr,
                                "{}read: {value}: invalid character count specification",
                                self.diagnostic_prefix()
                            );
                            return Err(self.finish_read_error(cmd, &stderr, 1));
                        }
                    } else if let Some(value) = word.strip_prefix("-u") {
                        read_fd = match parse_read_fd(value) {
                            Ok(fd) => Some(fd),
                            Err(()) => {
                                let _ = writeln!(
                                    stderr,
                                    "{}read: {value}: invalid file descriptor specification",
                                    self.diagnostic_prefix()
                                );
                                return Err(self.finish_read_error(cmd, &stderr, 1));
                            }
                        };
                    } else if let Some(value) = word.strip_prefix("-t") {
                        match parse_read_timeout(value) {
                            Ok(secs) => {
                                timeout_zero = secs == 0.0;
                                timeout_secs = Some(secs);
                            }
                            Err(()) => {
                                let _ = writeln!(
                                    stderr,
                                    "{}read: {value}: invalid timeout specification",
                                    self.diagnostic_prefix()
                                );
                                return Err(self.finish_read_error(cmd, &stderr, 1));
                            }
                        }
                    }
                    index += 1;
                }
                word if word.starts_with("-p") && word.len() > 2 => {
                    index += 1;
                }
                word if word.starts_with('-') && word.len() > 1 => {
                    let option = first_invalid_read_option(word).unwrap_or('?');
                    let _ = writeln!(
                        stderr,
                        "{}read: -{option}: invalid option",
                        self.diagnostic_prefix()
                    );
                    let _ = writeln!(stderr, "{READ_USAGE}");
                    return Err(self.finish_read_error(cmd, &stderr, 2));
                }
                word if !stop_scalar_names => {
                    seen_plain_name = true;
                    if is_valid_read_name(
                        word,
                        self.word_is_arrayref(cmd, index),
                        &self.shell_state.env_vars,
                    ) {
                        scalar_names.push(
                            crate::builtins::arrayref::take_arrayref_flag(word)
                                .1
                                .to_string(),
                        );

                        scalar_field_count += 1;
                    } else {
                        report_read_invalid_identifier(stderr, &self.diagnostic_prefix(), word);
                        invalid_name = true;
                        scalar_field_count += 1;
                        stop_scalar_names = true;
                    }
                    index += 1;
                }
                _ => {
                    index += 1;
                }
            }
        }

        Ok(ParsedReadOptions {
            array_name,
            delimiter,
            char_limit,
            exact_char_limit,
            raw,
            scalar_names,
            scalar_field_count,
            invalid_name,
            invalid_array_name,
            prompt,
            initial_text,
            read_fd,
            timeout_zero,
            timeout_secs,
        })
    }
}
