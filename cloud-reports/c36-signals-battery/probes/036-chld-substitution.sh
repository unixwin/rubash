trap 'echo received' CHLD
token=$(printf cargo)
echo captured-"$token"
