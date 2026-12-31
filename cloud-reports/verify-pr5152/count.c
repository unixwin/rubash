/* Linux/glibc only. Count public calls in a separate, untimed CLI run.
 * These benchmark bodies use builtins only, so there is no child to combine.
 */
#include <fcntl.h>
#include <stdatomic.h>
#include <stdio.h>
#include <unistd.h>

extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
static _Atomic unsigned long nm, nc, nr;

void *malloc(size_t n) {
    atomic_fetch_add_explicit(&nm, 1, memory_order_relaxed);
    return __libc_malloc(n);
}

void *calloc(size_t n, size_t size) {
    atomic_fetch_add_explicit(&nc, 1, memory_order_relaxed);
    return __libc_calloc(n, size);
}

void *realloc(void *ptr, size_t n) {
    atomic_fetch_add_explicit(&nr, 1, memory_order_relaxed);
    return __libc_realloc(ptr, n);
}

__attribute__((destructor)) static void report(void) {
    char buf[128];
    int len = snprintf(buf, sizeof buf, "%lu %lu %lu\n",
                       atomic_load(&nm), atomic_load(&nc), atomic_load(&nr));
    int fd = open("counts", O_WRONLY | O_CREAT | O_EXCL, 0600);
    if (fd == -1 || write(fd, buf, len) != len || close(fd) != 0)
        _exit(125);
}
