x='abBA'
a=(A 'b c' a)
p='a?'
shopt -s globstar
b=("$(printf '[%s]' "$((${u:-$(((0?${#x}:3) + 1))}))" "${a[*]/$p/${n:-Z}}")" d/**/[ab]$((${#x} % 2 + 1)))
printf '%s\n' "${#b[@]}" "${b[@]}"
