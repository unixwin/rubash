# arm: fd
# about: an undo save falls back below SHELL_FD_BASE once every slot >= 10 is taken
# gnu-source: redir.c:1296-1316 add_undo_redirect (F_DUPFD SHELL_FD_BASE, then F_DUPFD 0)
# plan: fd=13
# gnu-prelude: ulimit -n 13
exec {a}>/dev/null
{ echo inner; } > /dev/null; echo "group=$? a=$a"
echo hi > /dev/null; echo "builtin=$?"
