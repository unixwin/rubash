x=''
g='a?'
cat <(printf '%s\n' "${v:-$((${#x} % 3))}" d/$(printf %s "$g")*)
