x='a/a.b'
shopt -s dotglob
a=(ba aaa 'x y')
set -- ${x:-d/{a,b}*.*} d/*/${u:-*}* $((${#a[1]} - 3))
printf '%s\n' "$#" "$@"
