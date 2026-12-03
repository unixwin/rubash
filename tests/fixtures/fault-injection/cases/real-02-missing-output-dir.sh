# arm: real
# about: output redirection into a directory that does not exist (ENOENT at open)
# gnu-source: redir.c:135 redirection_error (default arm)
echo x > nodir/out.txt; echo "trunc=$?"
echo x >> nodir/out.txt; echo "append=$?"
printf -v v '%s' y > nodir/out.txt; echo "printf_v=$? v=${v:-unset}"
{ echo inner; } > nodir/out.txt; echo "group=$?"
