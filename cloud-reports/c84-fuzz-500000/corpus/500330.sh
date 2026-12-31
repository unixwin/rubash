shopt -s nocaseglob
n=1
a=('' 'a*' 'a:a')
p='a'
x=''
r=x
shopt -s globstar
g='?'
cat <(printf '%s\n' $(printf '%s:' "$(printf '[%s]' d/?$(($((n % 3)) % 2 + 1)).?xt "${#a[*]}" "$(((${u:-5} == ${u:-$((${#a[1]}))})))")" "${a[@]/%$p/$(($(printf %s $((${#a[*]} % 3))) + 1))}" "${!r}" > >(cat)) "${a[$((1 & 3))%3]}") <(printf '%s:' d/**/$g.* "${a[$((${u:-$((1 % 3))} * 2))%3]}")
