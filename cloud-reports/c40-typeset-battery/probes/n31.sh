# Query a two-link cycle using the variable-existence test
typeset -n ring=link link=ring
[[ -v ring ]]
echo "$?"
