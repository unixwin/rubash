shopt -s nullglob
g='a?'
set -- 'a b' '' ba
a=('a b' '' aba)
cat < <(printf '<%s>\n' d/$(printf %s "$g") "$(($(((${u:-2}?${#@}:${#a[1]}) % 3))))")
