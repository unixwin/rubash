set -- a bb aba
n=3
shopt -s dotglob
x='aba'
b=("$((($(printf %s $((${u:-4} + 1)))?${#@}:n) % 3))" d/*/[!b]*.?xt ${x#[aA]?})
(( ${#b[@]} > $((($((n)) - (${u:-3} == ${#x})) % 3)) ))
