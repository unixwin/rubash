x=''
n=5
a=(ba aaa 'x y')
r=x
set -- a bb aba
p='a'
for i in a$(cat <(cat <(printf '%s:' "$(cat <(printf '<%s>\n' "${x/#[ab]/$((n & 3))}" "${a[*]//?/$((${u:-5}))}"))" "${!r}")))_ "${a[$(((n ^ ${#@}) % 3))%3]}" "${a[1]/$p/}"; do printf '<%s>\n' "$i"; done
