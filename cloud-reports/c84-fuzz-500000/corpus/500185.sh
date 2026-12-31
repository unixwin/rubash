shopt -s nullglob
n=4
a=('a b' '' aba)
cat <(printf '<%s>\n' d/?$((n % 2 + 1)).txt "${a[@]@Q}" "$(((0 - ${u:-2}) & 3))")
