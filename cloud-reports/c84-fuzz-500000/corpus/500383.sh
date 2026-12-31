x='abBA'
n=5
shopt -s globstar
a=(ba aaa 'x y')
shopt -s nocaseglob
set -- 'a b' '' ba
set -- pre"$(cat <(printf '<%s>\n' d/?$(((${u:-5} & ${u:-5}) % 2 + 1)).* "${x: -1:$((${u:-$((0 % 3))} & 3))}" "$(((n - (${u:-3} * 4)) * 2))") <(printf '%s:' d/**/?$((0 % 2 + 1)).* ${a[$((n & 3))%3]}))"_ ${a[@]: $(($((${u:-2} + 1)) & 3)):1} d/[ab]$(((5?${u:-5}:${#@}) % 2 + 1)).?xt
printf '%s\n' "$#" "$@"
