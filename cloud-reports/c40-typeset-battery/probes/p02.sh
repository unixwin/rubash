# Distinguish an unset array declaration from an initialized empty one
declare -a plain filled=()
declare -A dict table=()
typeset -p plain filled dict table
