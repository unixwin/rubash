# Assign through a reference to a lowercase target
typeset -l sink
declare -n link=sink
link=FoX
echo "$link/$sink"
