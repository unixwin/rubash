x='a:b:c'
n=2
a=('' 'a*' 'a:a')
shopt -s nocaseglob
g='[ab]?'
p='a?'
cat <(printf '<%s>\n' "$(printf '%s\n' "${w:=$(((${u:-$((${u:-2} + 1))} > (${#x}?n:3)) + 1))}" ${a[@]/#[ab]/<&>})" ${x##a*} d/*/a*.?xt) <(printf '[%s]' d/*/[!b]** d/$(printf %s "$g").?xt "${x/$p/$((${u:-$((${u:-5}))} + 1))}")
