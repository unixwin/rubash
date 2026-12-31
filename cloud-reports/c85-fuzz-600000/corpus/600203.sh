x=by
v=$(
  (
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          case "$x" in
            a*)
              trap 'echo "RETURN:$?:$x"' RETURN
              printf '%s\n' "87:$?:$x"
              echo "err:$x" >&2
              trap - RETURN
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return 3
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer bx
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
