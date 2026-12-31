x='aba'
shopt -s globstar
a=('' 'a*' 'a:a')
p='a*'
s=$(printf '[%s]' "${v:-${v:-$(((${u:-$((${#x} % 3))} + ${u:-4}) & 3))}}" d/**/[ab]$((${#a[0]} % 2 + 1)).?xt "${x/%$p/$((5))}")
printf '%s\n' "${s//a/_}"
