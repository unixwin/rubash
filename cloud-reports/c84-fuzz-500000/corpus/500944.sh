shopt -s globstar
g='z*'
a=('a b' '' aba)
set -- '' 'a*' 'x y'
x='a:b:c'
set -- d/**/$(printf %s "$g") ${a[$(($((${#@} * 2)) % 3))%3]} "${x/#?/${n:-Z}}"
printf '%s\n' "$#" "$@"
