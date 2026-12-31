n=3 thunk='n++' ref=thunk
v=$((first=ref, thunk=--n, second=ref))
printf '%s %s %s %s %s\n' "$v" "$first" "$second" "$thunk" "$n"
