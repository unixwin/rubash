trap 'echo begin; kill -USR1 $$; echo end' WINCH
trap 'echo inner' USR1
kill -WINCH $$
echo done
