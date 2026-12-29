"""Linux observer for the descriptor set delivered to an external command."""

import errno
import os


def inherited_fds():
    # listdir closes its own directory fd before it returns. Verify every
    # candidate without opening another descriptor or imposing an upper bound.
    for fd in sorted(map(int, os.listdir("/proc/self/fd"))):
        try:
            os.fstat(fd)
        except OSError as exc:
            if exc.errno != errno.EBADF:
                raise
        else:
            yield fd


if __name__ == "__main__":
    for number in inherited_fds():
        print(number)
