x='a*b?'
shopt -s nullglob
g='z*'
b=("${x/%a/<&>}" d/$(printf %s "$g").?xt)
printf '%s\n' "${#b[@]}" "${b[@]}"
