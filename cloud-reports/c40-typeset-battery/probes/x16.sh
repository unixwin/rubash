# Add export after locking a value
declare -r owner=ops
typeset -x owner
/usr/bin/printenv owner
