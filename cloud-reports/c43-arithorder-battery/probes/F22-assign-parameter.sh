print_state() { printf '%s %s %s %s\n' "$1" "$2" "$i" "$j"; }
i=2 j=0
print_state "$((j=i++))" "$((++i+j--))"
