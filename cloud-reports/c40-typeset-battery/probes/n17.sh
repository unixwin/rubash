# Declare a direct self-reference at top level
typeset -n knot=knot
echo "status=$?"
declare -p knot
