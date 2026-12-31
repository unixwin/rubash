# Distinguish a declared integer from an empty assignment
declare -i units
echo "${units-unbound}"
units=
echo "<$units>"
