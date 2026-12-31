x=a
outer() {
  local x=$1
  inner() {
    local v=$x
    case "$x$i" in
      a|b?)
        (
          (
            {
              printf '%s ' "52:$x"
              :
            } >out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    return 0
  }
  ! inner b
  echo "fn:$?:$x"
}
outer "$x" b
