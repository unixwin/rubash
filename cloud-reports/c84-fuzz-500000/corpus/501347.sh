a=(ba aaa 'x y')
x='a/a.b'
set -- a bb aba
set -- "$(cat < <(printf '[%s]' prea${a[1]/?/<&>}RR ${x%%*a}))" "$@" "${a[*]: -1:$(((1 + 3) + 1))}"
printf '%s\n' "$#" "$@"
