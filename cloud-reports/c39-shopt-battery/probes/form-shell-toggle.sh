shopt -so pipefail
false | true
echo $?
shopt -uo pipefail
false | true
