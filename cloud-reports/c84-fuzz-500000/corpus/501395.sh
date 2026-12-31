shopt -s dotglob
g='a*'
x='aba'
p='a'
a=(ba aaa 'x y')
n=3
printf '%s:' d/$g.?xt "${x//$p/<&>}" $((${#a[@]} - (${#x} * n))) > >(cat)
