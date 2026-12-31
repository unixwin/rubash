# Create an absent target by appending through a chain
typeset -n face=back back=store
echo "${face-unset}"
face+=coin
declare -p store back face
