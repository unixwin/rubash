a=(ba aaa 'x y')
x='a b a'
r=x
printf '%s:' "$(cat <(printf '%s:' ${a[*]: -1:1} ${!r}))" d/a' '*.*
