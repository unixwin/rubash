shopt -s extglob
flip() { shopt -u extglob; }
flip
printf '%s\n' @(x|y)
