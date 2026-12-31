a=('' 'a*' 'a:a')
set -- A 'ab c' a
g='[ab]?'
cat <(cat <(printf '%s:' "${w:=${a[1]^a}}" "$(($(printf %s $(((0 + ${#@}) & 3))) % 3))" d/$(printf %s "$g").*))
