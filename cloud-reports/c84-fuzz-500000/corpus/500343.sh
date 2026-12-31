set -- a bb aba
x='aba'
r=x
a=('' 'a*' 'a:a')
set -- "${#@}" ${!r} $((${#a[1]} * $(printf %s $((${u:-4} * 2)))))
printf '%s\n' "$#" "$@"
