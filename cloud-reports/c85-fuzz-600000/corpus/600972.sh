x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    case "$x" in
      [ab]*)
        {
          trap 'echo "EXIT:$?:$x"' EXIT
          x+=z
          printf '%s\0' "3:$x:$i:$j"
          (exit 3)
        } 2>&1 >out
        echo "fd:$?"
        cat out
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return "$?"
  }
  ! inner b
  echo "fn:$?:$x"
}
outer ab "$x"
