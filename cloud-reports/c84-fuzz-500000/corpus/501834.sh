shopt -s nocaseglob
n=3
x='a/a.b'
set -- a bb aba
s=$(printf '<%s>\n' d/${u:-[!b]*}* $((((n ^ n) & (n?${#x}:${#@})) * 2)))
printf '%s\n' "${s//a/_}"
