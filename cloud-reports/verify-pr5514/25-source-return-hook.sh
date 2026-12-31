shopt -s extdebug
armed=0
trap 'echo skip; echo kept' RETURN
trap 'if [[ $armed == 1 ]]; then armed=0; echo hit; (exit 2); fi' DEBUG
source ./arm.inc
echo source=$?
