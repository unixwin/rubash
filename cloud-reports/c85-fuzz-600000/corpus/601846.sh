x=by
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
outer() {
  local x=$1
  inner() {
    local v=$x
    (
      (
        case "$x" in
          a*|b*)
            {
              x+=z
              printf '%s\n' "63:$x:$i:$j"
              echo "err:$x" >&2
            } >>out 2>&1
            echo "fd:$?"
            cat out
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    return 3
  }
  inner "$x" next
  echo "fn:$?:$x"
}
outer ab "$x"
trap - DEBUG
echo "end:$?:$x"
