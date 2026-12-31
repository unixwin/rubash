trap 'echo slow' HUP
s=$(trap -p)
t=$( :; trap -p )
printf '<%s>\n' "$s" "$t"
