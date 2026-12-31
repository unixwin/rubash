a=(ba aaa 'x y')
n=4
set -- '' 'a*' 'x y'
set -- ${a[@]: -1:$(((n?0:${#@}) * 2))} d/*/${u:-[!b]*}.txt ${a[*]^^}
printf '%s\n' "$#" "$@"
