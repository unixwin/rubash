# Use an unset arithmetic operand in a shift
declare -i field='(spare+3)<<2'
echo "$field"
