# Try a temporary assignment before a regular builtin
typeset -r mark=red
mark=blue echo invoked
echo "$?:$mark"
