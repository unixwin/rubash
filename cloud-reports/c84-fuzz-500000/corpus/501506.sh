shopt -s nocaseglob
g='[!x]*'
set -- "${v:-$((2))}" d/$g.*
printf '%s\n' "$#" "$@"
