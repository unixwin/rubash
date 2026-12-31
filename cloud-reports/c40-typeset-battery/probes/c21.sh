# Inspect case attributes after unset and rebind inside a function
f() {
  typeset -u lab=on
  unset lab
  lab=again
  declare -p lab
}
f
