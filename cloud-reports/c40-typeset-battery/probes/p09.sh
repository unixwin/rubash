# Query a scalar with plus-case options and inspect the next assignment
declare -u field=old
declare +u -p field
field=new
echo "$field"
