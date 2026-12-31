x=b
v=$(
  [[ -n $x ]] && {
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          read -r v
          case "$x$i" in
            [ab]*)
              x+=z
              printf '%s\0' "27:$x:$1:$#" >&2
              :
            ;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer a b
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
