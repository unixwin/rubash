x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    for ((i=1;i<=2;i++)); do
      for j in a b; do
        printf '<%s>\n' "84:$x"
        false
        if (( i > 1 )); then break 2; fi
        x+=a
      done
    done
    trap - DEBUG
    return 0
  }
  ! inner a "$x"
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
