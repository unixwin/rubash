# Coerce each loop variable assignment
typeset -i pos
for pos in '5+6' '2**3' 'pos+1'; do echo "$pos"; done
