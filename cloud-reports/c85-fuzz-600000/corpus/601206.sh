x=a
[[ -n $x ]] && {
  {
    read -r v
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x$i" in
          [ab]*)
            (
              (
                (( n+=1 ))
                printf '%s ' "37:$x:$v"
                false
              ) &
              wait -f "$!"
              echo "wait:$?"
            )
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer a b
  } 3>out 2>&1 >&3 <<<"in-$x"
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
