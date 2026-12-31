x=a
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          (
            set -m
            (
              printf '%s\n' "72:$x:$1:$#"
              (exit 0)
              exit "$?"
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        cat out
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
