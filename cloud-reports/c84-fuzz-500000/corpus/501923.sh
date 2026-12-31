shopt -s dotglob
a=('a b' '' aba)
b=(d/${u:-a' '*}.?xt "${a[$((${u:-$((2 + 1))} + 1))%3]}" d/${u:-.*}*)
printf '%s\n' "${#b[@]}" "${b[@]}"
