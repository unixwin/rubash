x=a
(
  set -m
  (
    {
      read -r v
      if [[ $x = a* ]]; then
        case "$x" in
          [ab]*)
            outer() {
              local x=$1
              inner() {
                local v=$x
                printf '%s ' "67:$x:$v"
                :
                return "$?"
              }
              inner b
              echo "fn:$?:$x"
            }
            outer ab "$x"
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      else
        echo "no:$x"
      fi
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
    exit 0
  ) &
  wait
  echo "wait:$?"
)
echo "end:$?:$x"
