n=1
a=(ba aaa 'x y')
set -- d/a*$(((1 + n) % 2 + 1)).?xt "${a[$((n & 3))%3]}"
printf '%s\n' "$#" "$@"
