# Use an assignment default on a readonly empty value
typeset -r blank=
echo "${blank:=fallback}"
echo "after:$?"
