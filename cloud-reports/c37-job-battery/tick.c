// Linux foreground/background fixture for the c37 scripts.
#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static void delay(int ms) {
    struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
    while (nanosleep(&t, &t) < 0 && errno == EINTR) {}
}

static void await_file(const char *name) {
    for (int i = 0; i < 2500; ++i) {
        if (access(name, F_OK) == 0) return;
        delay(2);
    }
    fprintf(stderr, "tick timed out waiting for %s\n", name);
    exit(125);
}

static void watch_hup(void) {
    // Block HUP before announcing readiness. Inspect pending signals after
    // the parent shell has terminated, even if the job has been disowned.
    sigset_t mask;
    sigemptyset(&mask);
    sigaddset(&mask, SIGHUP);
    if (sigprocmask(SIG_BLOCK, &mask, NULL) || signal(SIGHUP, SIG_DFL) == SIG_ERR)
        exit(125);
    int fd = open("ready", O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd < 0 || close(fd)) exit(125);
    await_file("released");
    if (sigpending(&mask)) exit(125);
    puts(sigismember(&mask, SIGHUP) ? "HUP" : "clear");
}

static void state(int pid) {
    char path[64], row[512];
    snprintf(path, sizeof path, "/proc/%d/stat", pid);
    FILE *file = fopen(path, "r");
    if (!file) {
        puts("gone");
        return;
    }
    if (!fgets(row, sizeof row, file) || !strrchr(row, ')')) exit(125);
    fclose(file);
    char c = strrchr(row, ')')[2];
    puts(c == 'T' ? "stopped" : c == 'Z' ? "zombie" : "live");
}

int main(int argc, char **argv) {
    if (argc < 2) return 125;
    if (!strcmp(argv[1], "watch")) watch_hup();
    else if (!strcmp(argv[1], "ready")) await_file("ready");
    else if (!strcmp(argv[1], "state") && argc == 3) {
        state(atoi(argv[2]));
        return 0;
    } else if (!strcmp(argv[1], "tty")) {
        delay(90);  // Let the invoking shell complete fg before sampling.
        int fd = open("/dev/tty", O_RDONLY);
        pid_t group = tcgetpgrp(fd);
        puts(group < 0 ? "no tty" : group == getpgrp() ? "foreground" : "background");
    } else if (!strcmp(argv[1], "stop")) {
        signal(SIGTSTP, SIG_DFL);
        raise(SIGTSTP);
    } else if (!strcmp(argv[1], "freeze")) raise(SIGSTOP);
    else if (!strcmp(argv[1], "input")) raise(SIGTTIN);
    else if (!strcmp(argv[1], "output")) raise(SIGTTOU);
    else delay(atoi(argv[1]));
    return argc > 2 ? atoi(argv[2]) : 0;
}
