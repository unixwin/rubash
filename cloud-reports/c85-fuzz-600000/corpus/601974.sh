x=by
v=$(
  (( $# == 0 )) && {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            trap 'echo "DEBUG:$?:$x"' DEBUG
            case "$x" in
              a|b?)
                (( n+=1 ))
                printf '%s\n' "7:$x:$i:$j"
                false
              ;&
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
            trap - DEBUG
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
