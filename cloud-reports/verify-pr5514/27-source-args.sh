shopt -s extdebug
set -- outer
armed=0
marker=unset
trap 'echo skip; marker=kept' RETURN
trap 'if [[ $armed == 1 ]]; then armed=0; echo hit; (exit 2); fi' DEBUG
source ./arm.inc inner
printf 'source=%s marker=%s arg=%s\n' "$?" "$marker" "$1"
