// Linux fixture for table.sh and cycle.sh. Build in the runner's temporary cwd.
#include <fcntl.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int cycle(int turns) {
    // The child can reach main before the initial tcsetpgrp in its parent.
    pid_t group = getpid();
    while (tcgetpgrp(0) != group) {
        if (!isatty(0)) return 42;
        sched_yield();
    }
    if (getpgrp() != group) return 42;
    int ready = open("ready", O_WRONLY);
    if (ready < 0) return 43;
    for (int i = 0; i < turns; ++i) {
        // A foreground SIGCONT can race our stop. Count only a resume
        // with the shell owning the terminal, and acknowledge it to bg.
        do {
            if (raise(SIGSTOP)) return 44;
        } while (tcgetpgrp(0) == group);
        if (write(ready, "x", 1) != 1) return 45;
        // After bg, wait for fg to give us the terminal before stopping again.
        while (tcgetpgrp(0) != group) {
            if (!isatty(0)) return 44;
            sched_yield();
        }
    }
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "cycle")) return cycle(atoi(argv[2]));

    // Each job acknowledges its open read end, then consumes exactly one byte.
    // The runner holds both FIFOs open so early/late opens cannot lose tokens.
    int gate = open("gate", O_RDONLY);
    int ready = open("ready", O_WRONLY);
    char token;
    if (gate < 0 || ready < 0 || write(ready, "x", 1) != 1 ||
        read(gate, &token, 1) != 1 || token != 'x') {
        perror("worker");
        return 45;
    }
    return 0;
}
