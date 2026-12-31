inner() { printf '%s %s %s %s\n' "$1" "$2" "$3" "$k"; }
outer() { inner "$((k++ + $2))" "$((--k + $1))" "$k"; }
k=2
outer "$((k--))" "$((k++))"
