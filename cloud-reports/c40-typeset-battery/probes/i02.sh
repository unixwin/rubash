# Reevaluate a variable containing an expression after its operand changes
width=3
rule='width*width+1'
typeset -i area=rule
width=7
area=rule
echo "$area"
