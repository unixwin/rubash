n=4
a=(A 'b c' a)
x=''
r=x
cat <(printf '%s:' "$(printf '%s:' "${u:-$(($((5)) * 2))}" "$(($(printf %s $((n))) + 1))" ${a[@]/%?/})" ${#a[1]}) <(printf '<%s>\n' "${!r}" "${a[1]//[ab]/<&>}")
