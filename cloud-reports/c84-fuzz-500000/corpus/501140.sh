a=(ba aaa 'x y')
set -- '' 'a*' 'x y'
n=5
x='a*b?'
r=x
printf '[%s]' "$(cat <(printf '%s\n' "$((((${#a[0]} & ${#@}) | $(printf %s $((n & 3)))) + 1))" "${x@U}" d/?[12].txt) <(printf '%s\n' "${a[@]//[ab]/<&>}" "${a[1]: $((5)):$((${u:-$((n % 3))} % 3))}"))" ${!r} ${x//[ab]/X}
