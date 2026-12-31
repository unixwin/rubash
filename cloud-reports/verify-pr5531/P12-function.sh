f() {
  cat <<$"F"
$1
F
}
f arg
echo after
