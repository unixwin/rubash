a=('a b' '' aba)
set -- A 'ab c' a
n=1
shopt -s nullglob
shopt -s dotglob
cat <(cat <(printf '%s:' "$(cat <(cat <(printf '<%s>\n' "$(printf '[%s]' "$(cat <(printf '%s:' "${a[@]^^}" "${@:1:2}" "${a[$(((1 & ${u:-1}) * 2))%3]}"))" $((n % 3)) $((${u:-2} % 3)))" d/*/${u:-?[12]})))" d/?[12]* d/?$((${#a[*]} % 2 + 1)).txt))
