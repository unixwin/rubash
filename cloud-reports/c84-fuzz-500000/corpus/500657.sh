set -- a bb aba
set -- pre$((${u:-4} * 2)):$# "${@:1:2}"
printf '%s\n' "$#" "$@"
