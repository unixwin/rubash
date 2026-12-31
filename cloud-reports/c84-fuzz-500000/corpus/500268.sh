x='abBA'
a=(ba aaa 'x y')
cat < <(printf '%s\n' "$(printf '%s\n' "${x%%[aA]?}" "${a[$(((4?${u:-4}:0)))%3]}")" d/.*.*)
