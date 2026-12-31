x='a:b:c'
p='a*'
set -- A 'ab c' a
a=('' 'a*' 'a:a')
g='[!x]*'
set -- a$(cat <(printf '%s:' "$(cat <(printf '%s:' "${x##$p}" "${x/%a/X}" "$(((${u:-1} * (${u:-4}?${#@}:${#a[@]})) * 2))"))" d/*/$g))R "${x/%[ab]/}"
printf '%s\n' "$#" "$@"
