# List a namespace with no attribute filter
typeset c40_b=blue c40_a=red c40_c
declare -n c40_d=c40_a
declare -p | /usr/bin/grep -E '^declare [^ ]+ c40_'
