trap 'echo restored-$?' RETURN
f() { trap 'return 5' USR1; kill -USR1 $$; echo late; }
set -T
f
echo result-$?
