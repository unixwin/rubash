# Clear the inherited export attribute only within a function
typeset -x title=global
f() {
  declare +x title=local
  /usr/bin/printenv title
  echo "local:$?:$title"
}
f
/usr/bin/printenv title
