x=ax
case "$x" in
  [ab]*)
    {
      read -r v
      set -T
      trap 'echo "DEBUG:$?:$x"' DEBUG
      if [[ -n $x ]]; then
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '%s\0' "57:$x:$v"
            :
            return 3
          }
          inner b
          echo "fn:$?:$x"
        }
        outer bx
      else
        echo "no:$x"
      fi
      trap - DEBUG
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
