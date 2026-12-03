# arm: fd
# about: {var} allocations saturate at the watermark (EMFILE) and a freed slot is reused
# gnu-source: redir.c:963-969 REDIR_VARASSIGN fcntl F_DUPFD SHELL_FD_BASE; the wrapper's undo saves hold fds 10 and 11
# plan: fd=14
# gnu-prelude: ulimit -n 14
exec {a}>/dev/null; r1=$?
exec {b}>/dev/null; r2=$?
exec {c}>/dev/null; r3=$?
exec {a}>&-
exec {d}>/dev/null; r4=$?
exec {b}>&- {d}>&-
echo "$r1:$a $r2:$b $r3:${c:-unset} $r4:$d"
