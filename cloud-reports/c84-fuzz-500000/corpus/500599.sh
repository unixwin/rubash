shopt -s nocaseglob
x='a/a.b'
b=("$(printf '%s\n' d/*.* ${x/?/<&>})" "$((0 + 1))")
printf '%s\n' "${#b[@]}" "${b[@]}"
