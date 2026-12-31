shopt -s dotglob
g='[!x]*'
shopt -s nullglob
set -- d/$(printf %s "$g").?xt "$((5 % 3))" d/a*$((${u:-2} % 2 + 1)).*
printf '%s\n' "$#" "$@"
