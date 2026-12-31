# Unset through two links and re-create the final binding
data=first
typeset -n near=data far=near
unset far
echo "${data-gone}"
far=second
declare -p data near far
