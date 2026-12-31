# Assign through a reference to a locked target
declare -r origin=fixed
declare -n proxy=origin
proxy=move
echo "$?:$origin"
