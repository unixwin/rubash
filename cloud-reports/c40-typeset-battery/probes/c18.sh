# Keep a local lowercase binding separate from a global uppercase one
declare -u flag=on
g() { declare -l flag=MAYBE; echo "$flag"; }
g
flag=off
echo "$flag"
