shopt -s globstar
n=1
g='?'
set -- A 'ab c' a
set -- pred/**/[ab]$((n % 2 + 1)).?xt:$# d/**/$g.txt "${2:-x}"
printf '%s\n' "$#" "$@"
