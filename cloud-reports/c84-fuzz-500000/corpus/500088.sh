set -- '' 'a*' 'x y'
shopt -s globstar
n=5
b=("${@//a/B}" d/**/${u:-a' '*}.?xt $((n % 3)))
printf '%s\n' "${#b[@]}" "${b[@]}"
