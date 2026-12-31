shopt -s nocaseglob
b=(d/${u:-{a,b}*}.txt "$(($(printf %s $(((1 + ${u:-4}) % 3))) + 1))" d/z?)
printf '%s\n' "${#b[@]}" "${b[@]}"
