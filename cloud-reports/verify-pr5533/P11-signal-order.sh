trap 'echo low' USR1
trap 'echo high' USR2
# Send while the parent is waiting on this foreground subshell.
( kill -USR2 $$; kill -USR1 $$; kill -USR2 $$ )
echo done
