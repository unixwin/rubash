x=ax
if (( $# == 0 )); then
  (
    (
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      outer() {
        local x=$1
        inner() {
          local v=$x
          printf '%s ' "20:$?:$x" >&2
          :
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
