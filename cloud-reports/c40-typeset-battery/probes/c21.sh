# Keep the case attribute while unsetting and rebinding in a function
f() {
  typeset -u lab=on
  unset lab
  lab=again
  declare -p lab
}
f
