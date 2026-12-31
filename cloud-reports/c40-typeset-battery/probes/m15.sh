# Try to redeclare an associative variable as indexed
typeset -A bin=([nine]=9)
declare -a bin
echo "$?"
declare -p bin
