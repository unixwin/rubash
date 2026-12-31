# USR2 is pending when the lower-numbered USR1 trap sends it again.
trap 'echo begin; kill -USR2 $$; echo end' USR1
trap 'echo high' USR2
( kill -USR2 $$; kill -USR1 $$ )
echo done
