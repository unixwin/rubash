# Unset and rebind a previously exported name
declare -x note=early
unset note
note=late
/usr/bin/printenv note
echo "$?:$note"
