# Take the safe arm of a conditional expression
typeset -i rate='0 ? 5/0 : 2**5'
echo "$rate"
