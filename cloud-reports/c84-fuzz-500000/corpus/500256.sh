set -- a bb aba
n=1
a=(A 'b c' a)
printf '[%s]' $(printf '[%s]' "$(cat <(printf '%s:' $((5 % 3)) "${@:1:2}"))" "$(($((${u:-4} + 1)) % 3))") $(((n?${#a[0]}:${#a[*]}) * 2)) d/${u:-[ab]?}.?xt >&2
