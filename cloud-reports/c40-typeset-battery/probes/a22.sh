# Inherit an indexed value locally and append in the function
declare -a shelf=(g h)
f() { typeset -Ia shelf; shelf+=(i); echo "${shelf[*]}"; }
f
echo "${shelf[*]}"
