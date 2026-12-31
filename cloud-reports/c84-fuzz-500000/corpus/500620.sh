g='a?'
x='a:b:c'
a=(A 'b c' a)
p='*a'
shopt -s nocaseglob
n=3
b=("$(cat <(printf '[%s]' ${u:-${u:-d/*/$(printf %s "$g").*}} "${x/#[ab]/<&>}" "${#a[@]}") <(printf '[%s]' "${a[@]/#a/X}" ${a[@]/#$p/$(((${u:-5}?${u:-4}:${u:-4})))}))" d/[ab]$((n % 2 + 1))*)
(( ${#b[@]} > $(((5 != ${u:-2}))) ))
