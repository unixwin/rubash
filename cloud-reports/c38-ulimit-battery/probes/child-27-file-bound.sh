ulimit -Sf 2 && python3 -c '
import os
f = os.open("test.bin", os.O_WRONLY | os.O_CREAT, 0o600)
print(os.write(f, bytes(2049)))
try:
    os.write(f, b"x")
except OSError as e:
    print(e.errno, os.fstat(f).st_size)
'
