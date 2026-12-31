shopt -s nullglob
set -- '' 'a*' 'x y'
a=('a b' '' aba)
set -- $(printf '<%s>\n' d/${u:-?[12]}.?xt ${@//a/B} ${a[@]: -1:1}) ${#a[1]}
printf '%s\n' "$#" "$@"
