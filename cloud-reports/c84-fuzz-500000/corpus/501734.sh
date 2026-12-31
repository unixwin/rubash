shopt -s nocaseglob
shopt -s nullglob
a=(A 'b c' a)
set -- '' 'a*' 'x y'
set -- $(cat <(printf '%s:' d/a*$(((${u:-1}?${u:-5}:2) % 2 + 1))* d/?[12].txt d/*/**)) "${a[$(((${#@} > ${u:-5}) & 3))%3]}" "$@"
printf '%s\n' "$#" "$@"
