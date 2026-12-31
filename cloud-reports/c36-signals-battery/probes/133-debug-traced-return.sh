set -T
f() { return 3; }
trap 'echo returned-$?' RETURN
trap 'echo tick-$?' DEBUG
f
echo main-$?
