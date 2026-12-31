a=(ba aaa 'x y')
x='abBA'
n=1
b=("$(cat <(printf '%s\n' "${a[@]//[ab]/${n:-Z}}" "${a[@]#*a}"))" ${x//?/<&>})
(( ${#b[@]} > $((n % 3)) ))
