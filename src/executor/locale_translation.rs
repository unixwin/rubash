//! rubash#3261: WHEN `$"..."` strings are translated.
//!
//! GNU bash translates a locale string while the reader builds the word
//! (parse.y:5582 read_token_word -> locale.c:532 locale_expand), so the
//! state that decides a translation — the LC_MESSAGES chain, TEXTDOMAIN,
//! TEXTDOMAINDIR and the extquote/noexpand_translation options — is the one
//! in effect when the reader pulled the command, not when it executes
//! (GNU 5.3.20 probes, all from script files):
//!
//! * a whole line is read before any of it runs:
//!   `TEXTDOMAIN=dom; echo $"msg"` prints the msgid, the next line's
//!   `echo $"msg"` the translation (and `unset TEXTDOMAIN; echo $"msg"`
//!   still translates);
//! * a function body is translated when the DEFINITION is read: a
//!   function defined before TEXTDOMAIN is set keeps printing msgids after
//!   it is set (`declare -f` shows the rewritten `"msgid"` token);
//! * `eval` strings and sourced files are read one command at a time, as
//!   they execute.
//!
//! Rubash lexes a script file or `-c` string up front, where no locale
//! string is translated (the lexer cooks `$"msgid"` exactly like
//! `"msgid"`, which is what GNU produces in the C locale). The executor
//! therefore re-derives a word holding a locale string at its expansion
//! funnels, from the token text the reader would have produced
//! (crate::gettext::rewrite_locale_strings), under the read-time state:
//!
//! * a command of the reader's top list records the state when its SOURCE
//!   LINE is first reached (the rubash#353 / rubash#2772 discipline for
//!   read-time `$'...'` decoding), and every word expanded while it runs —
//!   compound bodies, `$(...)` bodies included — sees that record;
//! * a command of an eval'd string's or sourced file's own top list (the
//!   DISCARD-boundary lists) takes the live state when it starts;
//! * a function call runs under the state recorded when its definition
//!   executed, so a body behaves as if translated at definition time.
//!
//! Outside any reader list (host API entry points) the live state applies.

use super::*;
use std::sync::Arc;

use crate::gettext::{ReaderContextGuard, TranslationContext};

impl Executor {
    /// One locale/domain variable as GNU's get_string_value reads it
    /// (arrays project to element 0), empty values counting as unset —
    /// every consumer in locale.c ignores an empty value.
    fn translation_variable(&self, name: &str) -> Option<String> {
        let stored = self.shell_state.env_vars.get(name)?;
        let value = self.scalar_parameter_value(name, stored)?;
        let value = crate::locale::decode_to_visible_text(&value);
        (!value.is_empty()).then_some(value)
    }

    /// The translation state of the shell's current variable values, or
    /// `None` when locale.c:427 localetrans would return every msgid
    /// unchanged (no TEXTDOMAIN, a C/POSIX LC_MESSAGES chain).
    pub(in crate::executor) fn live_translation_context(&self) -> Option<Arc<TranslationContext>> {
        // LANGUAGE is glibc's own getenv read (see gettext.rs); pin the
        // inherited value before any command can unset it.
        crate::gettext::capture_startup_language();
        let domain = self.translation_variable("TEXTDOMAIN")?;
        // locale.c:345 get_locale_var("LC_MESSAGES"): LC_ALL >
        // LC_MESSAGES > LANG.
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .find_map(|name| self.translation_variable(name))
            .unwrap_or_default();
        if !crate::gettext::messages_locale_translates(&locale) {
            return None;
        }
        // locale.c:185 set_locale_var binds the domain to TEXTDOMAINDIR
        // (bindtextdomain); a relative directory is resolved against the
        // current directory, as dcigettext.c does at lookup time.
        let dirs = match self.translation_variable("TEXTDOMAINDIR") {
            Some(dir) => vec![self.session_path(self.resolve_shell_path(&dir))],
            None => crate::gettext::default_catalog_dirs(self.shell_root_locale_dir()),
        };
        let vars = &self.shell_state.env_vars;
        TranslationContext::new(
            &locale,
            &domain,
            dirs,
            crate::builtins::shopt::option_enabled(vars, "noexpand_translation"),
            crate::builtins::shopt::option_enabled(vars, "extquote"),
        )
        .map(Arc::new)
    }

    /// The simulated POSIX tree's `/usr/share/locale` when the host
    /// configured a shell root (Windows), consulted for domains no
    /// TEXTDOMAINDIR binds.
    fn shell_root_locale_dir(&self) -> Option<std::path::PathBuf> {
        if !cfg!(windows) {
            return None;
        }
        ["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"]
            .iter()
            .any(|name| {
                self.shell_state
                    .env_vars
                    .get(*name)
                    .is_some_and(|value| !value.is_empty())
            })
            .then(|| self.resolve_shell_path("/usr/share/locale"))
    }

    /// The state a word expanded now was read under: the innermost reader
    /// pin on this thread, the live state when no reader pinned one.
    pub(in crate::executor) fn effective_translation_context(
        &self,
    ) -> Option<Arc<TranslationContext>> {
        match crate::gettext::installed_reader_context() {
            Some(installed) => installed,
            None => self.live_translation_context(),
        }
    }

    /// Pin the read-time state of `command` for the duration of its
    /// execution when it belongs to a reader list (the reader's top list
    /// or an eval'd string's / sourced file's own list). Nested lists —
    /// compound, loop and function bodies — were read with their
    /// enclosing command and keep its pin.
    pub(in crate::executor) fn reader_translation_guard(
        &self,
        command: &CommandNode,
    ) -> Option<ReaderContextGuard> {
        if !self.at_discard_boundary() {
            return None;
        }
        let context = match command
            .line
            .filter(|_| self.evalerror_exec_depth.get() == 1)
        {
            // The reader's own list: a whole source line is read before
            // any of its commands runs, so the line's FIRST command fixes
            // the state for all of them.
            Some(line) => self
                .line_translation_contexts
                .borrow_mut()
                .entry(line)
                .or_insert_with(|| self.live_translation_context())
                .clone(),
            None => self.live_translation_context(),
        };
        Some(ReaderContextGuard::install(context))
    }

    /// Pin the state the definition of function `name` was read under for
    /// the duration of a call (GNU stores the body already translated).
    pub(in crate::executor) fn function_translation_guard(
        &self,
        name: &str,
    ) -> Option<ReaderContextGuard> {
        let location = self.shell_state.function_definition_locations.get(name)?;
        Some(ReaderContextGuard::install(
            location.read_translation.clone(),
        ))
    }

    /// The raw word with every `$"msgid"` the reader would have translated
    /// rewritten to its quoted translation, or `None` when the word keeps
    /// its lexed value (no locale string, nothing translates).
    pub(in crate::executor) fn translate_locale_raw(&self, raw: &str) -> Option<String> {
        if !raw.contains("$\"") {
            return None;
        }
        let context = self.effective_translation_context()?;
        crate::gettext::rewrite_locale_strings(raw, &context)
    }

    /// A list word (for/select/case subject) re-derived from its
    /// translated token text: `(value, rewritten raw)`.
    pub(in crate::executor) fn translated_list_word(&self, raw: &str) -> Option<(String, String)> {
        let rewritten = self.translate_locale_raw(raw)?;
        let value =
            crate::lexer::word_value_from_raw(&rewritten, self.posix_mode_enabled(), false).0;
        Some((value, rewritten))
    }
}
