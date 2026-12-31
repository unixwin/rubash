# Lock the reference itself and write through it
origin=first
typeset -nr gate=origin
gate=second
echo "$?:$origin"
unset -n gate
echo "$?"
declare -p gate
