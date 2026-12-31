a=('' 'a*' 'a:a')
set -- A 'ab c' a
g='[!x]*'
cat <(cat <(printf '<%s>\n' "$(cat < <(printf '%s:' "${a[*]^^}" ${@//a/B}))" d/$(printf %s "$g").*))
