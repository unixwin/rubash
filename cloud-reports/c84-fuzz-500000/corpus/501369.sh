g='[!x]*'
a=(A 'b c' a)
printf '%s\n' "${v:-d/$(printf %s "$g").*}" "${a[$((3))%3]}" >&2
