a=(A 'b c' a)
n=2
g='*'
set -- a bb aba
cat <(cat <(printf '%s:' "$(cat <(printf '<%s>\n' ${a[*]: $(($((2)) % 3)):$((n % 3))} d/$g.?xt "${a[@]/#a/$((${#@}))}"))" $@ d/*/${u:-*}.?xt))
