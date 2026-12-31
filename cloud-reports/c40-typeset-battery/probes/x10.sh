# Mark an associative array with a zero key
typeset -Ax aliases=([0]=zero)
declare -p aliases
/usr/bin/printenv aliases
