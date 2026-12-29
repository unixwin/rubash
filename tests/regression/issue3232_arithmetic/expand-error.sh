n=0 v=9
v=$((n++, 2#2)); printf 'tail:%s\n' "$?"
printf '%s:%s:%s\n' "$?" "$v" "$n"
