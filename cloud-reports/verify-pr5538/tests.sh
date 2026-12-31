#!/bin/sh
# Run from the root of the revision under test. Keep going after a failed group.
set -eu
unset BASH_ENV WINUXSH_ROOT
# On a fresh target, child launches from --lib can fall back to libtest itself.
timeout -k 10s 300s cargo build --locked --bin rubash
failed=0
run_group() {
    printf '\n$ cargo test --locked %s\n' "$*"
    timeout -k 10s 300s cargo test --locked "$@" || failed=1
}

run_group --lib executor::job_builtins::
run_group --lib jobs
run_group -p rubash-jobs --lib
for module in issue2529_job_lifetime issue2768_subshell_job_table_regressions \
              issue2892_coproc_read_eof_regressions issue2928_job_death_notice_c_mode_regressions \
              issue2931_jobs_x_form_check_regressions
do
    run_group --test issues_2700_2799 "$module::"
done
run_group --test issues_4200_4299 issue4572_4594_rework_pins::issue4594_
exit "$failed"
