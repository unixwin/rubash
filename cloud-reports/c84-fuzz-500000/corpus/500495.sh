shopt -s nocaseglob
x='a/a.b'
shopt -s dotglob
set -- A 'ab c' a
a=('a b' '' aba)
n=4
g='[ab]?'
cat <(printf '%s\n' d/a' '** ${x%a*} d/${u:-?[12]}.?xt $((${#@} + (${#a[@]} != 1)))) <(printf '<%s>\n' "$((${#x}))" "$((${u:-$(((n < n)))} * 2))" d/*/$g*)
