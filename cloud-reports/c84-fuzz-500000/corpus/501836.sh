a=(ba aaa 'x y')
n=3
set -- 'a b' '' ba
set -- ${a[$((n * 2))%3]} "${a[$(((0 * ${#@}) * 2))%3]}"
printf '%s\n' "$#" "$@"
