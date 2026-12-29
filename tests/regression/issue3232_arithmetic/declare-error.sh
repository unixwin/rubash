n=0 v=9 other=0
declare -i v='n++, 2#2' other=99; printf 'tail:%s\n' "$?"
printf '%s:%s:%s:%s\n' "$?" "$v" "$n" "$other"
