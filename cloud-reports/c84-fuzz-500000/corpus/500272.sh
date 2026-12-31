shopt -s nocaseglob
g='[ab]?'
shopt -s dotglob
a=(ba aaa 'x y')
n=5
set -- A 'ab c' a
cat <(printf '%s\n' "$(printf '[%s]' Ld/$(printf %s "$g")_ d/*/$g*)" "${a[$(((3?n:n) + 1))%3]}") <(printf '%s:' "${a[1]: -1:1}" ${2:-x})
