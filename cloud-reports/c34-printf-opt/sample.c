// CPU stack sampler for the single-threaded Linux x86-64 workloads.
// Loaded ONLY for separate profile runs. See profile.py for the record layout.
#define _GNU_SOURCE
#include <errno.h>
#include <link.h>
#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/time.h>
#include <ucontext.h>
#include <unistd.h>

// libunwind8 runtime ABI (the development package isn't needed).
extern int unw_backtrace(void **buffer, int size);

static uintptr_t base, limit;
static int fd;

static int executable(struct dl_phdr_info *info, size_t size, void *arg) {
    if (*info->dlpi_name) return 0;
    base = info->dlpi_addr;
    for (int i = 0; i < info->dlpi_phnum; i++) {
        const ElfW(Phdr) *p = &info->dlpi_phdr[i];
        if (p->p_type == PT_LOAD && (p->p_flags & PF_X))
            limit = base + p->p_vaddr + p->p_memsz;
    }
    return 1;
}

static void sample(int sig, siginfo_t *info, void *ctx) {
    int saved = errno;
    uintptr_t pc = ((ucontext_t *)ctx)->uc_mcontext.gregs[REG_RIP];
    void *stack[100];
    int n = unw_backtrace(stack, 100);
    int start = 0;
    while (start < n && (uintptr_t)stack[start] != pc) start++;
    // Drop the handler and signal trampoline. Use 1 for frames outside
    // the executable. An all-zero record means the unwind failed.
    uintptr_t record[96] = {0};
    for (int i = start; i < n && i - start < 96; i++) {
        uintptr_t ip = (uintptr_t)stack[i] - (i != start); // caller return PC
        record[i - start] = (ip >= base && ip < limit) ? ip - base : 1;
    }
    if (write(fd, record, sizeof record) != sizeof record) _exit(120);
    errno = saved;
}

__attribute__((constructor)) static void enable_sampling(void) {
    const char *dest = getenv("C34_FD");
    if (!dest) return;
    fd = atoi(dest);
    dl_iterate_phdr(executable, NULL);
    void *warmup[8];
    unw_backtrace(warmup, 8);
    struct sigaction sa = {.sa_sigaction = sample, .sa_flags = SA_RESTART | SA_SIGINFO};
    sigemptyset(&sa.sa_mask);
    struct itimerval interval = {{0, 1000}, {0, 1000}};
    if (!limit || sigaction(SIGPROF, &sa, NULL) || setitimer(ITIMER_PROF, &interval, NULL))
        _exit(121);
}
