# Change a global target through a local reference and declare -g
value=outer
f() { declare -n dest=value; declare -g dest=written; declare -p dest; }
f
declare -p value dest
