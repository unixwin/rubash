x=a
case "$x" in
  a|b?)
    {
      v=$(
        outer() {
          local x=$1
          inner() {
            local x=$1
            set -E
            trap 'echo "ERR:$?:$x" >&2' ERR
            [[ $x = a* ]] && {
              (( n+=1 ))
              printf '%s\0' "17:$x" >&2
              false
            } || echo "fallback:$?"
            trap - ERR
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      )
      echo "sub:$?:$v"
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
