shopt -s dotglob
set -- a bb aba
set -- ${v:-d/?$((${u:-4} % 2 + 1))*} "${#@}"
printf '%s\n' "$#" "$@"
