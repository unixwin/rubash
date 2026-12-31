x='a/a.b'
r=x
set -- '' 'a*' 'x y'
p='a?'
for i in "$(cat <(printf '<%s>\n' ${!r} "${!r}" ${@: -2}))" "${x//$p/}"; do printf '<%s>\n' "$i"; done
