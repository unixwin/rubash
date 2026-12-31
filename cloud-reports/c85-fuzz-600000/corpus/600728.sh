x=a
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        if [[ -n $x ]]; then
          x+=z
          printf '%s\n' "68:$?:$x" >&2
          (exit 4)
        else
          echo "no:$x"
        fi
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer "$x" b
exit "$?"
