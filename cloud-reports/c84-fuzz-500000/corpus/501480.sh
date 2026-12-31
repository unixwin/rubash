a=(ba aaa 'x y')
n=1
b=($(cat <(printf '%s\n' "${a[*]/#?/}" "${a[@]/%?/${n:-Z}}")) "${#a[@]}" $(($(printf %s $((n + 1))))))
printf '%s\n' "${#b[@]}" "${b[@]}"
