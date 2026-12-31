shopt -s dotglob
g='a*'
x=''
a=('' 'a*' 'a:a')
set -- 'a b' '' ba
cat <(printf '%s\n' d/*/$g* ${x@Q} "${#a[*]}" $((${#a[0]} + (${u:-3} > ${#a[*]})))) <(printf '%s\n' "${@: -2}" d/${u:-[!b]*}.* "${#@}")
