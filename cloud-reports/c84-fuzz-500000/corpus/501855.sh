a=('' 'a*' 'a:a')
n=1
shopt -s nocaseglob
shopt -s dotglob
b=("$(printf '<%s>\n' $(printf '[%s]' "$((${u:-2}))" ${a[@]//[ab]/$((n * 2))}) d/?$((${u:-$((${u:-5} * 2))} % 2 + 1)))" "$((${u:-$((3 % 3))} + 1))" d/a*.txt)
(( ${#b[@]} > $((n % 3)) ))
