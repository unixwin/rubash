x='a:b:c'
a=('a b' '' aba)
g='z*'
set -- "${x:-${a[$(((${u:-1} < 0) % 3))%3]}}" d/$g.?xt ${#x}
printf '%s\n' "$#" "$@"
