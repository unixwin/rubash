trap 'echo begin; kill -USR1 $$; echo end' CHLD
trap 'echo inner' USR1
/bin/true
echo done
