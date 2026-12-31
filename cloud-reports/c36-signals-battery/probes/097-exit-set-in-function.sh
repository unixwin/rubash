f() { trap 'echo out-"$1"-$?' EXIT; return 9; }
set -- script
f call
echo result-$?
exit 2
