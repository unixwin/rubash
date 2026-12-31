# Clear export and replace the value in one step
typeset -x lane=old
declare +x lane=new
declare -p lane
/usr/bin/printenv lane
