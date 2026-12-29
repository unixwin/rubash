//! Dynamic-fd detection, dup-walk endpoint inspection, and prescan unit tests.

use super::*;

/// Whether the command's redirect lists (plain or heredoc) carry
/// any `{var}` entry — the entries whose descriptor binding exists
/// only once the dynamic-fd applier has run (redir.c:1470
/// redir_varassign). Stage auxiliary walks bracket themselves with
/// that applier when this holds (rubash#2613); lists without `{var}`
/// entries take the exact pre-#2613 path.
pub(in crate::executor) fn command_has_dynamic_fd_var_redirects(cmd: &CommandNode) -> bool {
    cmd.redirects
        .iter()
        .any(|redirect| redirect.fd_var.is_some())
        || cmd
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.fd_var.is_some())
}

pub(super) fn redirect_fd_or_default(redirect: &Redirect, default_fd: u32) -> u32 {
    redirect.fd.unwrap_or_else(|| {
        redirect
            .operator
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(default_fd)
    })
}

/// rubash#4000: the walk-level form of `FdEntry::dup_file_endpoints`
/// (rubash#2613/#3706). A `>&N`/`<&N` dup binds the target an
/// INDEPENDENT kernel duplicate of the source's open file
/// description — GNU's dup2 gives the redirector its own descriptor
/// on the same description (redir.c:1193 do_redirection_internal),
/// so the move arm's `close (redir_fd)` (redir.c:1231, r_move_*)
/// retires only the source's descriptor and an earlier `1>&9` in the
/// same list keeps writing. An Rc-cloned SharedFile instead aliases
/// the FileFd the move's persist close retires
/// (close_persistent_output_fd, rubash#1235), and the flush writes a
/// closed descriptor (`echo: write error: Bad file descriptor`).
/// FileFd::duplicate is the same F_DUPFD_CLOEXEC / DuplicateHandle
/// save dup: same open file description, shared offset, independent
/// handle. A dup failure (descriptor exhaustion) falls back to the
/// shared clone — the walk must not fail a redirect GNU's
/// descriptor-table dup2 performs without allocating a fresh number.
pub(super) fn dup_walk_file_endpoint(file: &Rc<FileFd>) -> Rc<FileFd> {
    file.duplicate().unwrap_or_else(|_| Rc::clone(file))
}

/// rubash#4000: apply dup_walk_file_endpoint to a resolved dup
/// target — only SharedFile carries a retirable kernel handle.
pub(super) fn dup_walk_bound_target(target: OutputTarget) -> OutputTarget {
    match target {
        OutputTarget::SharedFile(file) => OutputTarget::SharedFile(dup_walk_file_endpoint(&file)),
        other => other,
    }
}

/// Whether fd `fd` is dup2-able in the state the scan has reached: the
/// overlay decides first (fds this command's earlier redirects opened or
/// closed), then the fd table; an absent entry for fds 0-2 is the
/// process's implicit stdio — always open, exactly the fallback
/// open_compound_output_redirects documents for its own dups.
/// rubash#2316: whether the endpoint fd `fd` is bound to, in the
/// state the gate scan has reached, is a connected socket. The
/// scan's positional overlay (the binding the last earlier entry of
/// the same list recorded for the fd) decides first; with no
/// earlier binding the ambient table judges, through the #2276
/// spelling-open error (Some exactly for socket endpoints).
pub(in crate::executor) fn scan_endpoint_is_socket(
    executor: &Executor,
    fd: u32,
    opened_socket: &HashMap<u32, bool>,
) -> bool {
    match opened_socket.get(&fd) {
        Some(is_socket) => *is_socket,
        None => executor.fd_alias_spelling_open_error(fd).is_some(),
    }
}

pub(in crate::executor) fn dup_source_fd_open(
    table: &FdTable,
    fd: u32,
    opened: &HashMap<u32, bool>,
) -> bool {
    if let Some(is_open) = opened.get(&fd) {
        return *is_open;
    }
    if table.has_entry(fd) {
        !table.is_closed(fd)
    } else {
        fd <= 2
    }
}

/// GNU redir.c:149-176 redirection_error EBADF filename. The naming
/// follows the redirect's INSTRUCTION, and the TRANSLATE_REDIRECT
/// overwrite touches flags/rflags only (redir.c:891-894) — the
/// instruction redirection_error's switch sees is the one the parser
/// built:
/// - NUMBER instructions (`N>&M` / `N>&M-` literal digits —
///   r_duplicating_input/output, r_move_input/output) name the SOURCE
///   fd: `itos(redirectee.dest)` (redir.c:157-162). `fallback` carries
///   that dest (the parsed source; -1 cases pass the redirector).
/// - r_move_*_word hits `default` → `itos(redirector.dest)` for EVERY
///   redirector, 0/1 included (a word move never reaches the
///   r_duplicating_*_word arms).
/// - r_duplicating_*_word names the operand word at redirectors 0/1
///   and `itos(redirector.dest)` otherwise (redir.c:163-176).
///   `raw_word` is the unexpanded target with any `&` marker and no
///   dash stripping: a trailing `-` is what make_cmd.c:704-716 turned
///   into the move family, so it selects the word-move naming arm.
pub(in crate::executor) fn dup_bad_fd_name(
    raw_word: &str,
    redirector: u32,
    fallback: u32,
) -> String {
    let base = raw_word.strip_suffix('-').unwrap_or(raw_word);
    let move_word = base.len() != raw_word.len();
    if !base.is_empty() && base.chars().all(|ch| ch.is_ascii_digit()) {
        return fallback.to_string();
    }
    if move_word || redirector > 1 {
        redirector.to_string()
    } else {
        base.to_string()
    }
}

#[cfg(test)]
mod redirect_prescan_tests {
    use super::*;
    use crate::parser::RedirectKind;

    fn entry(kind: RedirectKind, fd: Option<u32>) -> Redirect {
        Redirect {
            kind,
            fd,
            fd_var: None,
            operator: String::new(),
            operator_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target: String::new(),
            target_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target_start_position: None,
            append: false,
            clobber: false,
            memo_source: None,
        }
    }

    #[test]
    fn only_mirror_projections_are_deduplicated() {
        let mut cmd = CommandNode::new();
        let mut r = entry(RedirectKind::Output, Some(1));
        r.operator = ">".into();
        r.target = "a\x1fb".into();
        cmd.redirects = vec![r.clone(), r.clone()];
        r.target_start_position = Some((9, 12));
        r.fd_var = Some("v".into());
        cmd.redirect_out = Some(Box::new(r.clone()));
        r.fd = Some(2);
        cmd.redirect_err = Some(Box::new(r.clone()));
        cmd.redirect_err_append = Some(Box::new(r));
        let rows = Executor::redirect_gate_candidates(&cmd);
        assert_eq!(rows.len(), 3);
        assert!(std::ptr::eq(rows[0], &cmd.redirects[0]));
        assert!(std::ptr::eq(rows[1], &cmd.redirects[1]));
        assert!(std::ptr::eq(rows[2], cmd.redirect_err.as_deref().unwrap()));
    }

    #[test]
    fn synthetic_operator_preserves_legacy_key_collision() {
        let mut a = entry(RedirectKind::Output, Some(1));
        a.operator = ">".into();
        a.target = "x\x1fSome(2)\x1fy".into();
        let mut b = entry(RedirectKind::Output, Some(2));
        b.operator = ">\x1fSome(1)\x1fx".into();
        b.target = "y".into();
        assert!(Executor::same_redirect_gate_key(&a, &b));
        b.target.push('z');
        assert!(!Executor::same_redirect_gate_key(&a, &b));
    }

    #[test]
    fn last_position_matches_each_ordered_suffix() {
        use RedirectKind::*;
        let mut dynamic = entry(Output, Some(1));
        dynamic.fd_var = Some("v".into());
        let entries = [
            entry(Input, None),
            entry(CombinedOutput, None),
            entry(Append, Some(0)),
            entry(DuplicateOutput, None),
            dynamic,
            entry(HereString, Some(42)),
            entry(CloseInput, Some(42)),
            entry(ClobberOutput, Some(2)), // trailing mirror
        ];
        let candidates: Vec<_> = entries.iter().collect();
        let last = last_redirect_binds(&candidates, 7);
        assert_eq!(last, HashMap::from([(0, 2), (1, 3), (2, 1), (42, 6)]));
        // With no real list, the final mirror counts as a later binder.
        let mirrors = last_redirect_binds(&candidates, 0);
        assert_eq!(mirrors.get(&2), Some(&7));
        assert_eq!(redirect_bound_fds(&entries[4]), [None, None]);
        assert!(last_redirect_binds(&[], 0).is_empty());
    }
}
