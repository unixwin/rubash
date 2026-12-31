ulimit -Sf 5 && exec python3 -c 'import resource as r; print(r.getrlimit(r.RLIMIT_FSIZE))'
