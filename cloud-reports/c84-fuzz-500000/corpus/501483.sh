x='a:b:c'
a=(A 'b c' a)
n=1
g='z*'
set -- '' 'a*' 'x y'
set -- "${v:-${v:-${x:+$(((${#a[0]} & (n == 5))))}}}" d/$(printf %s "$g") "${#@}"
printf '%s\n' "$#" "$@"
