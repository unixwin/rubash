shopt -s nocaseglob
g='a*'
a=(ba aaa 'x y')
x='Az ab'
n=4
b=("$(printf '%s:' d/$(printf %s "$g").* ${a[*]: -1:$((${#x} + 1))} ${a[$(((n < ${u:-4}) * 2))%3]})" d/{a,b}*.txt)
printf '%s\n' "${#b[@]}" "${b[@]}"
