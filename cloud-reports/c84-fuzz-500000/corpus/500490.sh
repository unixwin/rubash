x='a/a.b'
n=4
a=('' 'a*' 'a:a')
shopt -s dotglob
g='?'
printf '<%s>\n' "$(cat <(printf '%s:' $(cat <(printf '<%s>\n' $((${#x} + 1)) d/${u:-z?})) "$(((${u:-1}?n:${#a[@]}) + 1))" d/*/$(printf %s "$g").txt))" "$((($((3 & 3)) ^ ${u:-$((${#a[0]} + 1))}) % 3))"
