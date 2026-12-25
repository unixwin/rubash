//! rubash#3232: saving a descriptor must not cost a system call for every
//! descriptor already open. Counted rather than timed, with a preloaded
//! fcntl(2) wrapper, so a loaded machine cannot change the verdict.
//!
//! GNU 5.3.20 makes 3 F_GETFD calls per `exec 9</dev/null 9<&-` at any
//! number of open descriptors.
#![cfg(target_os = "linux")]

use std::process::Command;

const COUNTER: &str = r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
static unsigned long probes;
int fcntl(int fd, int cmd, ...) {
    static int (*next)(int, int, ...);
    va_list ap;
    va_start(ap, cmd);
    void *arg = va_arg(ap, void *);
    va_end(ap);
    if (!next) next = (int (*)(int, int, ...))dlsym(RTLD_NEXT, "fcntl");
    if (cmd == F_GETFD) __atomic_add_fetch(&probes, 1, __ATOMIC_RELAXED);
    return next(fd, cmd, arg);
}
__attribute__((destructor)) static void report(void) {
    FILE *out = fopen(getenv("PROBE_COUNT"), "w");
    if (out) { fprintf(out, "%lu", probes); fclose(out); }
}
"#;

#[test]
fn saving_a_descriptor_does_not_probe_every_open_one() {
    let dir = std::env::temp_dir().join(format!("rubash-fd-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("count.c"), COUNTER).expect("write counter");
    let built = Command::new("cc")
        .current_dir(&dir)
        .args(["-shared", "-fPIC", "-o", "count.so", "count.c", "-ldl"])
        .status();
    if !built.is_ok_and(|status| status.success()) {
        eprintln!("skipped: no C compiler");
        return;
    }
    let probes = |rounds: u32| -> u64 {
        let script = format!(
            "for ((i=56;i<256;i++)); do eval \"exec $i</dev/null\" || exit 1; done\n\
             for ((i=0;i<{rounds};i++)); do exec 9</dev/null 9<&-; done\n"
        );
        let status = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .args(["-c", &script])
            .env("LD_PRELOAD", dir.join("count.so"))
            .env("PROBE_COUNT", dir.join("probes"))
            .status()
            .expect("run rubash");
        assert!(status.success());
        let count = std::fs::read_to_string(dir.join("probes")).expect("read count");
        count.parse().expect("a number")
    };
    let per_round = (probes(100) - probes(0)) / 100;
    let _ = std::fs::remove_dir_all(&dir);
    // The open numbers reach the top of the table, where the search starts:
    // about 200 probes a round without the poll.
    assert!(
        per_round >= 1,
        "expected at least 1 F_GETFD call per redirection, got {per_round}"
    );
    assert!(per_round < 40, "{per_round} F_GETFD calls per redirection");
}
