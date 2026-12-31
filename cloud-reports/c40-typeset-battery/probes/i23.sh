# Evaluate integer assignments in the loop body
typeset -i pos
for expr in '5+6' '2**3' 'pos+1'; do pos=$expr; echo "$pos"; done
