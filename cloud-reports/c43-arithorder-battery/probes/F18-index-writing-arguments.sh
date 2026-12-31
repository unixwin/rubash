visit() { printf '%s %s %s %s\n' "$1" "$2" "$i" "${a[*]}"; }
a=(4 8 12)
i=1
visit "$((a[i++]--))" "$((++a[--i]))"
