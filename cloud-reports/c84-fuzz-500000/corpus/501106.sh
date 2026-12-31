x='a*b?'
r=x
a=(ba aaa 'x y')
n=4
set -- "$(cat <(printf '%s:' "${!r}" "${!r}" "${x/%?/${n:-Z}}"))" "${a[@]: 1:$(((5 & n) + 1))}"
printf '%s\n' "$#" "$@"
