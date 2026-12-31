i=2
declare -i tally
tally='i+=4, i++ * 2'
printf '%s %s\n' "$tally" "$i"
