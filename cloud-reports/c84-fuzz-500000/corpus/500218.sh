x='a b a'
set -- '' 'a*' 'x y'
cat <(cat <(printf '[%s]' ${v:-$(cat <(printf '%s\n' "${x/a/}" "${x^^[ab]}"))} "${@:1:2}"))
