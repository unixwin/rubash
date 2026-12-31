shopt -s nocaseglob
n=4
a=('a b' '' aba)
x='a:b:c'
shopt -s globstar
b=("${w:=$(cat <(printf '%s:' d/a*$((n % 2 + 1)).?xt "${a[$((1 & 3))%3]}" d/?[12]))}" "${x%[aA]?}" d/**/[!b]*.txt)
printf '%s\n' "${#b[@]}" "${b[@]}"
