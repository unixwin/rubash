# Query a global value from beneath a local shadow with -gp
declare -i hue=5
f() { typeset -u hue=blue; declare -gp hue; declare -p hue; }
f
