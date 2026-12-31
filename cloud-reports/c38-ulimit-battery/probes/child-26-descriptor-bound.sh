ulimit -Sn 37 && python3 -c '
import os
for fd in (36, 37):
    try:
        print(os.dup2(1, fd))
    except OSError as e:
        print(fd, e.errno)
'
