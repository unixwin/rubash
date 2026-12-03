# arm: fd
# about: a {var} dup and a {var} input open at the watermark
# gnu-source: redir.c:1142-1147 (duplicating REDIR_VARASSIGN F_DUPFD), redir.c:963-969 (opened REDIR_VARASSIGN F_DUPFD)
# plan: fd=13
# gnu-prelude: ulimit -n 13
exec {a}>&1; r1=$?
exec {b}</dev/null; r2=$?
echo "$r1:$a $r2:${b:-unset}"
