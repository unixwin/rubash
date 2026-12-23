//! set/shopt option-state regressions (GNU bash 5.3 baseline, byte-verified
//! against a local GNU bash 5.3.20 build of third_party/bash @ 9c46586,
//! "Bash-5.3 patch 20").
//!
//! Ownership: builtins/set.def (set_builtin, set_shellopts,
//! get_current_options / set_current_options), builtins/shopt.def
//! (toggle_shopts, set_bashopts), flags.c (change_flag, which_set_flags),
//! general.c (posix_vars, set_posix_options).
//!
//! Two kinds of pins live here:
//!
//! - FAIL-FIRST behavior pins (`ff_*`): fail on rubash 1.5.8 (335bd26)
//!   and pass with the set/shopt option-state patch. Each names the GNU
//!   source line that decides the byte.
//! - GUARD pins (`guard_*`): pass before and after; they fence the
//!   semantics the patch's fast paths re-implement ($- order, SHELLOPTS
//!   order, the posix walk, local - restore, BASHOPTS rebinds).
//!
//! The allocation-budget pins (`alloc_*`) only build with
//! `--features alloc-counter` (rubash#2812) and are fail-first as well:
//! they bound allocations per loop iteration, net of an empty-loop
//! baseline, at a level the pre-patch write paths exceed.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .env_remove("SHELLOPTS")
        .env_remove("BASHOPTS")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("BASH_COMPAT")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

// ---------------------------------------------------------------------
// FAIL-FIRST behavior pins
// ---------------------------------------------------------------------

/// GNU set.def:531-575 set_shellopts walks every o_options[] row,
/// including the binary readline option `vi` (set.def:235).
/// bash 5.3.20: `braceexpand:hashall:interactive-comments:vi`.
#[test]
fn ff_shellopts_lists_vi() {
    let (stdout, stderr, code) = rubash("set -o vi; echo \"$SHELLOPTS\"");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "braceexpand:hashall:interactive-comments:vi\n");
    assert_eq!(code, Some(0));
}

/// set.def:200 `emacs` row; set_edit_mode turns vi off when emacs goes on.
/// bash 5.3.20: `braceexpand:emacs:hashall:interactive-comments`.
#[test]
fn ff_shellopts_lists_emacs() {
    let (stdout, _, _) = rubash("set -o vi; set -o emacs; echo \"$SHELLOPTS\"");
    assert_eq!(stdout, "braceexpand:emacs:hashall:interactive-comments\n");
}

/// set.def:210 `history` row (enable_history_list).
/// bash 5.3.20: `braceexpand:hashall:history:interactive-comments`.
#[test]
fn ff_shellopts_lists_history() {
    let (stdout, _, _) =
        rubash("set -o history; echo \"$SHELLOPTS\"; set +o history; echo \"$SHELLOPTS\"");
    assert_eq!(
        stdout,
        "braceexpand:hashall:history:interactive-comments\nbraceexpand:hashall:interactive-comments\n"
    );
}

/// The exported SHELLOPTS a child sees carries the editing mode too.
/// bash 5.3.20 prints `vi` from the child's `set -o` listing view.
#[test]
fn ff_exported_shellopts_carries_vi() {
    let (stdout, _, _) = rubash("set -o vi; export SHELLOPTS; env | grep '^SHELLOPTS='");
    assert_eq!(
        stdout,
        "SHELLOPTS=braceexpand:hashall:interactive-comments:vi\n"
    );
}

/// GNU set_current_options (set.def:358-386) restores the posix_vars
/// through set_posix_options (general.c:157-163), a direct assignment
/// that never calls set_bashopts. After `set -o posix` (whose walk also
/// bypasses toggle_shopts, so BASHOPTS keeps its startup snapshot), a
/// function return that restores `local -` must leave BASHOPTS alone.
/// bash 5.3.20: `same`.
#[test]
fn ff_local_dash_restore_keeps_bashopts_snapshot() {
    let (stdout, stderr, _) = rubash(
        "set -o posix; b=$BASHOPTS; f(){ local -; }; f; \
         [[ $b == \"$BASHOPTS\" ]] && echo same || echo changed",
    );
    assert_eq!(stderr, "");
    assert_eq!(stdout, "same\n");
}

/// Same rule when the function itself flips posix inside the `local -`
/// frame: the restore puts the posix_vars back without a rebind.
/// bash 5.3.20: `same` / `inherit_errexit on` (sticky from the outer flip).
#[test]
fn ff_local_dash_restore_after_inner_posix_keeps_bashopts() {
    let (stdout, _, _) = rubash(
        "set -o posix; set +o posix; b=$BASHOPTS; f(){ local -; set -o posix; }; f; \
         [[ $b == \"$BASHOPTS\" ]] && echo same || echo changed; shopt inherit_errexit",
    );
    assert_eq!(stdout, "same\ninherit_errexit     \ton\n");
}

// ---------------------------------------------------------------------
// GUARD pins (pass before and after)
// ---------------------------------------------------------------------

/// flags.c:294-311 which_set_flags: table order, then `c`.
#[test]
fn guard_dollar_dash_order() {
    let (stdout, _, _) = rubash(
        "echo \"$-\"; set -eu -o pipefail -C -f -B -E -T -P; echo \"$-\"; set +eu +CfETP; echo \"$-\"",
    );
    assert_eq!(stdout, "hBc\nefhuBCEPTc\nhBc\n");
}

/// print_cmd.c:462: `x` is off while PS4 expands.
#[test]
fn guard_dollar_dash_inside_ps4_omits_x() {
    let (_, stderr, _) = rubash("PS4='+[$-] '; set -x; : hi; set +x");
    assert_eq!(stderr, "+[hBc] : hi\n+[hBc] set +x\n");
}

/// set.def:787-788: one set_shellopts after the whole word list; table
/// (alphabetical) order regardless of flag order.
#[test]
fn guard_shellopts_order_and_multi_flag_words() {
    let (stdout, _, _) = rubash(
        "set -o pipefail -o nounset -e; echo \"$SHELLOPTS\"; set -eu +e; echo \"$SHELLOPTS\"",
    );
    assert_eq!(
        stdout,
        "braceexpand:errexit:hashall:interactive-comments:nounset:pipefail\n\
         braceexpand:hashall:interactive-comments:nounset:pipefail\n"
    );
}

/// set.def:671-691 pre-scan: a bad letter applies nothing.
#[test]
fn guard_bad_letter_applies_nothing() {
    let (stdout, stderr, _) = rubash("set -e -Z; echo \"rc=$? $- $SHELLOPTS\"");
    assert!(stderr.contains("-Z: invalid option"), "{stderr:?}");
    assert_eq!(
        stdout,
        "rc=2 hBc braceexpand:hashall:interactive-comments\n"
    );
}

/// `set -e -- a b` and `set - a` through the positional fast path.
#[test]
fn guard_set_positional_paths_rebind_shellopts() {
    let (stdout, _, _) = rubash(
        "set -eu -- a b; echo \"$- $# $SHELLOPTS\"; set -x; set - z; echo \"$- $1 $SHELLOPTS\"",
    );
    assert_eq!(
        stdout,
        "ehuBc 2 braceexpand:errexit:hashall:interactive-comments:nounset\n\
         ehuBc z braceexpand:errexit:hashall:interactive-comments:nounset\n"
    );
}

/// GNU general.c posix_initialize walk + set.def:413-416 POSIXLY_CORRECT.
#[test]
fn guard_posix_walk_derived_options() {
    let (stdout, _, _) = rubash(
        "set -o posix; shopt inherit_errexit shift_verbose; echo \"[$POSIXLY_CORRECT]\"; \
         set +o posix; shopt inherit_errexit shift_verbose; echo \"[${POSIXLY_CORRECT-unset}]\"",
    );
    assert_eq!(
        stdout,
        "inherit_errexit     \ton\nshift_verbose       \ton\n[y]\n\
         inherit_errexit     \ton\nshift_verbose       \toff\n[unset]\n"
    );
}

/// shopt.def:470-487 toggle_shopts -> set_bashopts on every change, and a
/// redundant set still rebinds (refreshing a stale snapshot).
#[test]
fn guard_bashopts_rebinds_on_every_shopt_change() {
    let (stdout, _, _) = rubash(
        "shopt -s dotglob; echo \"$BASHOPTS\"; shopt -u dotglob; echo \"$BASHOPTS\"; \
         set -o posix; a=$BASHOPTS; shopt -s cmdhist; [[ $a == \"$BASHOPTS\" ]] && echo same || echo refreshed",
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout:?}");
    assert!(lines[0].split(':').any(|name| name == "dotglob"));
    assert!(!lines[1].split(':').any(|name| name == "dotglob"));
    assert_eq!(lines[2], "refreshed");
}

/// shopt.def:180-181: assoc_expand_once aliases array_expand_once and
/// both names render in BASHOPTS.
#[test]
fn guard_expand_once_alias_in_bashopts() {
    let (stdout, _, _) = rubash(
        "shopt -s assoc_expand_once; tr : '\\n' <<<\"$BASHOPTS\" | grep expand_once; \
         shopt -u array_expand_once; shopt assoc_expand_once",
    );
    assert_eq!(
        stdout,
        "array_expand_once\nassoc_expand_once\nassoc_expand_once   \toff\n"
    );
}

/// set.def:358-386 set_current_options flips only what differs and runs
/// the option side effects (ignoreeof binds IGNOREEOF).
#[test]
fn guard_local_dash_restores_set_and_posix_state() {
    let (stdout, _, _) = rubash(
        "f(){ local -; set -eu -o pipefail -o ignoreeof; set -o posix; echo \"in:$- ${IGNOREEOF-unset}\"; }; \
         f; echo \"out:$- ${IGNOREEOF-unset} $SHELLOPTS\"; shopt shift_verbose expand_aliases",
    );
    assert_eq!(
        stdout,
        "in:ehuBc 10\nout:hBc unset braceexpand:hashall:interactive-comments\n\
         shift_verbose       \toff\nexpand_aliases      \toff\n"
    );
}

/// `local -` covers set -o only (plus posix_vars); a shopt flip inside the
/// function survives the return, exactly as in GNU.
#[test]
fn guard_local_dash_does_not_restore_plain_shopts() {
    let (stdout, _, _) = rubash("f(){ local -; shopt -s nullglob; }; f; shopt nullglob");
    assert_eq!(stdout, "nullglob            \ton\n");
}

/// shopt.def:617-627 shopt_set_debug_mode drives functrace/errtrace.
#[test]
fn guard_extdebug_links_functrace_errtrace() {
    let (stdout, _, _) = rubash(
        "shopt -s extdebug; echo \"$-\"; echo \"$SHELLOPTS\"; shopt -u extdebug; echo \"$-\"",
    );
    assert_eq!(
        stdout,
        "hBETc\nbraceexpand:errtrace:functrace:hashall:interactive-comments\nhBc\n"
    );
}

/// flags.c:232: `set +r` is refused in a restricted shell; `$-` keeps r.
#[test]
fn guard_restricted_flag_in_dollar_dash() {
    let (stdout, _, _) = rubash("set -r; echo \"$-\"; set +r; echo \"rc=$? $-\"");
    assert_eq!(stdout, "hrBc\nrc=1 hrBc\n");
}

/// A forged unknown option key reads as set by name but never reaches
/// SHELLOPTS or $-.
#[test]
fn guard_forged_setopt_key_stays_out_of_shellopts() {
    let (stdout, _, _) = rubash("__RUBASH_SETOPT_bogus=1; set -e; echo \"$- $SHELLOPTS\"");
    assert_eq!(
        stdout,
        "ehBc braceexpand:errexit:hashall:interactive-comments\n"
    );
}

/// Hot loops of flips end in the right state.
#[test]
fn guard_flip_loops_settle_correctly() {
    let (stdout, _, _) = rubash(
        "for i in 1 2 3 4 5; do set -e; set +e; shopt -s nullglob; shopt -u nullglob; done; \
         false; echo \"survived $- $SHELLOPTS\"; shopt nullglob",
    );
    assert_eq!(
        stdout,
        "survived hBc braceexpand:hashall:interactive-comments\nnullglob            \toff\n"
    );
}

// ---------------------------------------------------------------------
// Allocation-budget pins (--features alloc-counter)
// ---------------------------------------------------------------------

#[cfg(feature = "alloc-counter")]
mod alloc_budgets {
    use std::process::Command;

    /// Total allocations of one `rubash -c script` run.
    fn alloc_count(script: &str) -> u64 {
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .env("RUBASH_ALLOC_STATS", "1")
            .env("LC_ALL", "C.UTF-8")
            .args(["-c", script])
            .output()
            .expect("run rubash");
        let stderr = String::from_utf8_lossy(&output.stderr);
        stderr
            .split_whitespace()
            .find_map(|token| token.strip_prefix("alloc_count="))
            .and_then(|value| value.parse().ok())
            .unwrap_or_else(|| panic!("no alloc stats in {stderr:?}"))
    }

    const N: u64 = 400;

    /// Allocations per iteration of `body`, net of an empty-body loop.
    fn per_iteration(prelude: &str, body: &str) -> u64 {
        let base = alloc_count(&format!("{prelude}; for ((i=0;i<{N};i++)); do :; done"));
        let with = alloc_count(&format!(
            "{prelude}; for ((i=0;i<{N};i++)); do {body}; done"
        ));
        with.saturating_sub(base) / N
    }

    /// `set -eu; set +eu`: per flag the pre-patch path allocated a key
    /// via format! + replace, a fresh key String and value String, then a
    /// Vec + join for SHELLOPTS (rebuilt once per FLAG, not per command).
    #[test]
    fn alloc_set_flip_budget() {
        let per = per_iteration(":", "set -eu; set +eu");
        assert!(
            per <= SET_FLIP_BUDGET,
            "set -eu; set +eu: {per} allocs/iteration"
        );
    }

    /// `shopt -s nullglob; shopt -u nullglob`: the pre-patch store_state
    /// materialized default_state() (13 Strings) on every change.
    #[test]
    fn alloc_shopt_flip_budget() {
        let per = per_iteration(":", "shopt -s nullglob; shopt -u nullglob");
        assert!(
            per <= SHOPT_FLIP_BUDGET,
            "shopt -s/-u: {per} allocs/iteration"
        );
    }

    /// Returning from `f(){ local -; }`: the pre-patch restore ran five
    /// full shopt set_option round trips even when nothing changed.
    #[test]
    fn alloc_local_dash_return_budget() {
        let per = per_iteration("f(){ local -; }", "f");
        assert!(
            per <= LOCAL_DASH_BUDGET,
            "local - call+return: {per} allocs/iteration"
        );
    }

    // Budgets: measured post-patch value plus headroom, each below the
    // measured pre-patch value (x86_64 Linux, rustc 1.97, 2026-12-19):
    //
    //   case                       pre-patch  post-patch  budget
    //   set -eu; set +eu                  59          39      48
    //   shopt -s/-u nullglob             106          72      85
    //   f(){ local -; }; f               295          82     120
    //
    // The headroom absorbs unrelated dispatch churn; a budget breach
    // means an option write path regained per-flag allocations.
    const SET_FLIP_BUDGET: u64 = 48;
    const SHOPT_FLIP_BUDGET: u64 = 85;
    const LOCAL_DASH_BUDGET: u64 = 120;
}
