x='a:b:c'
n=4
a=('' 'a*' 'a:a')
set -- 'a b' '' ba
cat <(printf '[%s]' "$(cat <(printf '%s:' "$(((${#x} < n) & 3))" ${a[@]/#[ab]/X} ${2:-x}))" "${a[1]%[aA]?}" "${@: -2}")
