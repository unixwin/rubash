set -- a bb aba
a=('a b' '' aba)
shopt -s dotglob
cat <(printf '<%s>\n' "$(cat <(printf '%s:' "${@:1:2}" ${a[$((${#a[0]} & 3))%3]}))" d/z?* "${2:-x}")
