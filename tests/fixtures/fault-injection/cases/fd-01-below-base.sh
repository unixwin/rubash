# arm: fd
# about: RLIMIT_NOFILE soft limit below SHELL_FD_BASE: the {var} allocation fails EINVAL
# gnu-source: redir.c:963-969 (REDIR_VARASSIGN fcntl F_DUPFD SHELL_FD_BASE + sys_error), redir.c:222 redirection_error default arm
# plan: fd=6
# gnu-prelude: ulimit -n 6
exec {v}>/dev/null; echo "rc=$? v=${v:-unset}"
