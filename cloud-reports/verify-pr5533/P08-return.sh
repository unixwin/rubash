trap 'echo outer; kill -USR2 $$; echo outer-tail' USR1
trap 'echo inner; return 4' USR2
f() { kill -USR1 $$; echo function-tail; }
f
echo status=$?
