//! Issue rubash#4460 regressions (CodeRabbit Major on the #3232 PR).
//!
//! The plain-scalar fast paths added for #3232 —
//! `try_execute_fast_plain_scalar_assignments` (command_prepare.rs) and
//! `bind_marks_free_scalar` (temporary_assignments.rs) — bound a bare
//! `GLOBIGNORE=...` without running the assignment hook, so the
//! sv_globignore side effect never landed and `dotglob` kept its old
//! value (the glob-side compensation in glob.rs only fires while the
//! current GLOBIGNORE value is non-empty, so it cannot rescue the
//! cleared state either).
//!
//! GNU contract (see issue313_globignore_empty_regressions for the full
//! matrix): variables.c { "GLOBIGNORE", sv_globignore } ->
//! pathexp.c setup_glob_ignore — assigning a NON-NULL GLOBIGNORE turns
//! the shared dotglob cell ON; assigning NULL (set-but-null) leaves the
//! cell unchanged; unsetting GLOBIGNORE turns it OFF. Rubash's slow
//! path materializes the side effect in the apply_shell_assignment
//! funnel; the fast paths bypass that funnel entirely.
//!
//! Fix: GLOBIGNORE joins the name-exclusion tables of BOTH fast paths,
//! so every bind of the name reaches the funnel hook.

use std::process::Command;

fn rubash_file(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-i4460-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(dir.join("d")).expect("scratch dir");
    std::fs::write(dir.join("d/.hidden"), b"").expect("dotfile");
    std::fs::write(dir.join("d/visible"), b"").expect("file");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash file");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// The dotglob cell state machine driven purely by bare assignments
/// (the shapes the fast paths bind): null-only leaves the cell off, a
/// non-null value (literal or via `$var`) turns it on, and clearing the
/// value afterwards leaves it on.
#[test]
fn globignore_bare_assignment_runs_dotglob_hook() {
    let (stdout, stderr, code) = rubash_file(concat!(
        "shopt -u dotglob\n",
        "GLOBIGNORE=\n",
        "shopt -q dotglob; echo \"null-only=$?\"\n",
        "v=bar\n",
        "GLOBIGNORE=$v\n",
        "shopt -q dotglob; echo \"from-var=$?\"\n",
        "shopt -u dotglob\n",
        "GLOBIGNORE=foo\n",
        "shopt -q dotglob; echo \"nonnull=$?\"\n",
        "GLOBIGNORE=\n",
        "shopt -q dotglob; echo \"cleared=$?\"\n",
    ));
    assert_eq!(stdout, "null-only=1\nfrom-var=0\nnonnull=0\ncleared=0\n");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

/// Same sequence observed through pathname expansion: once the hook
/// has run, `*` matches the dotfile even after GLOBIGNORE is cleared.
#[test]
fn globignore_bare_assignment_dotfiles_expand() {
    let (stdout, stderr, code) = rubash_file(concat!(
        "cd d\n",
        "shopt -u dotglob\n",
        "GLOBIGNORE=foo\n",
        "GLOBIGNORE=\n",
        "echo \"G=[$(echo *)]\"\n",
    ));
    assert_eq!(stdout, "G=[.hidden visible]\n");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}
