# Enumerate namerefs including one with no target
typeset -n unused
a=one
declare -n link=a chain=link
declare -pn
