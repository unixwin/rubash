# Export an unbound name, then supply a value
typeset -x ticket
/usr/bin/printenv ticket
echo "before=$?"
ticket=paid
/usr/bin/printenv ticket
