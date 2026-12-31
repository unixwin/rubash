x='abBA'
n=3
set -- A 'ab c' a
cat <(printf '<%s>\n' "${x/[ab]/$((n * 2))}" $(((n == (${#@}?${u:-1}:${u:-2})) * 2)))
