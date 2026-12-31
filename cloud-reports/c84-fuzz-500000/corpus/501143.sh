x=''
a=(ba aaa 'x y')
set -- ${x: 1:1} ${a[$((4))%3]}
printf '%s\n' "$#" "$@"
