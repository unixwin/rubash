shopt -s extglob
: >.env >.env.dev >config >env
set -- @(.env*|config)
printf '%s\n' "$#"
printf '<%s>\n' "$@"
