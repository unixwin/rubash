# Remove a readonly binding by name with unset -v
declare -r run=9
unset -v run
echo "$?/$run"
