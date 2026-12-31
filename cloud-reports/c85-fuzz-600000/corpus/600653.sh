x=ax
v=$(
  case "$x$1" in
    a*)
      {
        trap 'echo "ERR:$?:$x"' ERR
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '%s\0' "40:$x"
            (exit 0)
            return "$?"
          }
          inner b
          echo "fn:$?:$x"
        }
        outer bx
        trap - ERR
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
