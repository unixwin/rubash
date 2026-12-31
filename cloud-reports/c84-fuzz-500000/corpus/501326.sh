shopt -s nocaseglob
x='a:b:c'
r=x
set -- a bb aba
a=('' 'a*' 'a:a')
s=$(printf '%s:' "${w:=$(cat <(printf '%s:' d/${u:-{a,b}*}* "${!r}" "${@//a/B}"))}" "$(($(($((3 % 3)) % 3))))" "${a[1]%a*}")
printf '%s\n' "${s//a/_}"
