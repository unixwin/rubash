n=4
a=(A 'b c' a)
set -- d/${u:-a' '*}.* $(($(printf %s $((n & 3))) % 3)) "${a[1]/#a/<&>}"
printf '%s\n' "$#" "$@"
