x=by
outer() {
  local x=$1
  inner() {
    local x=$1
    (
      (
        case "$x$i" in
          a*|b*)
            {
              printf '%s\0' "28:$x:$i:$j"
              (exit 4)
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 0
  }
  ! inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
echo "end:$?:$x"
