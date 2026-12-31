# Break a cycle with unset -n and assign through the survivor
typeset -n north=south south=north
unset -n north
south=free
declare -p north south
