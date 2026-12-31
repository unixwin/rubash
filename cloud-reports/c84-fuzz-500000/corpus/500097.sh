shopt -s nocaseglob
a=(ba aaa 'x y')
x=''
r=x
set -- a bb aba
cat < <(printf '%s\n' d/*/*.* ${a[*]%%*a} "${!r}" $((${#@} * ${u:-$((${#a[0]}))})))
