a=('' 'a*' 'a:a')
p='[aB]'
shopt -s dotglob
set -- 'a b' '' ba
cat <(printf '[%s]' "${v:-${a[@]%%$p}}" "$(((${u:-$((${#a[@]} + 1))} != ${u:-1})))" d/[ab]?) <(printf '[%s]' "${a[1]/#$p/}" "${@:1:2}")
