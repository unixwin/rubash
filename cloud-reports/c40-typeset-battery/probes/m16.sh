# Promote a nonempty scalar to associative and retain the old value
pin=old
declare -A pin
pin[new]=next
echo "${pin[0]}:${pin[new]}:${#pin[@]}"
