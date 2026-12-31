# Export the evaluated integer after an append
typeset -ix fuel='8+4'
fuel+='2*5'
/usr/bin/printenv fuel
