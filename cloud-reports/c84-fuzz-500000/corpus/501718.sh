a=('' 'a*' 'a:a')
shopt -s nullglob
set -- "${u-${a[@]%*a}}" ${a[$((1 * 2))%3]} d/[ab]$(($(printf %s $((${#a[0]} % 3))) % 2 + 1)).txt
printf '%s\n' "$#" "$@"
