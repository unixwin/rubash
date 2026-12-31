shopt -s extglob
{ shopt -u extglob; }
printf '%s\n' @(x|y)
