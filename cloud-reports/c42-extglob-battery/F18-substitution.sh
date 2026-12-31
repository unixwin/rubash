shopt -u extglob
v=$(printf '%s' @(x|y))
printf '%s\n' "$v"
