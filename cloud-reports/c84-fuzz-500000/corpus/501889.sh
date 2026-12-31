shopt -s nocaseglob
g='[!x]*'
x='abBA'
b=("$(printf '<%s>\n' d/$(printf %s "$g").* "${#x}")" "${x: -1:2}" "${x: 1:1}")
printf '%s\n' "${#b[@]}" "${b[@]}"
