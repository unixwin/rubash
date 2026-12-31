shopt -s dotglob
x='a/a.b'
set -- 'a b' '' ba
n=2
for i in d/z? ${x##a*} $((${#@} * (${#x} > n))); do printf '<%s>\n' "$i"; done
