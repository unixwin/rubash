shopt -s extglob
: >root >stem
shopt -u extglob; printf '%s\n' @(root|stem)
