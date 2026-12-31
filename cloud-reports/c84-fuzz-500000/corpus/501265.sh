x=''
a=('a b' '' aba)
set -- a bb aba
b=("$(cat <(printf '%s\n' ${x} "$((($(printf %s $((1 & 3))) == ${u:-$((${u:-1} * 2))}) % 3))") <(printf '%s:' "${x/%[ab]/${n:-Z}}" d/*/[ab]?.?xt "${a[@]: -1:1}"))" "${#@}")
printf '%s\n' "${#b[@]}" "${b[@]}"
