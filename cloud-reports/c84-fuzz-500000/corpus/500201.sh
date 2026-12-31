a=('a b' '' aba)
shopt -s nocaseglob
g='a?'
x='a  B'
p='[aB]'
n=1
b=("$(printf '[%s]' "${a[1]@U}" d/$g.* ${x//$p/$((n * 2))})" "$((((n * ${u:-4}) < $((4 + 1))) * 2))")
printf '%s\n' "${#b[@]}" "${b[@]}"
