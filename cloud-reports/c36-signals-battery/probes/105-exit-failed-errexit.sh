set -e
trap 'echo exit-$?' EXIT
f() { ( exit 19 ); echo tail; }
f
echo past
