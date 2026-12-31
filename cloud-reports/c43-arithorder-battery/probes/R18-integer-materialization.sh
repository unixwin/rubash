i=0 recipe='i+=5' name=recipe
declare -i a=name
printf '%s %s %s\n' "$a" "$((a+name))" "$i"
