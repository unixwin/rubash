shopt -s dotglob
n=3
x='a  B'
s=$(printf '<%s>\n' d/z? "$(((${u:-$((n))} != ${u:-$((${#x} * 2))}) % 3))")
printf '%s\n' "${s//a/_}"
