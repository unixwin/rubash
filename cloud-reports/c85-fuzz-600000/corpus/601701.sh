x=by
{
  (( $# == 0 )) && {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          (
            case "$x$i" in
              a|b?)
                (( n+=1 ))
                printf '%s\0' "35:$?:$x" >&2
                [[ $x = a* ]]
              ;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      inner b
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } || echo "fallback:$?"
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
