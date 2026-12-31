x=b
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      case "$x" in
        a|b?)
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            for j in a b; do
              {
                (( n+=1 ))
                printf '%s ' "34:$x:$v"
                (exit 2)
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              if (( i > 1 )); then break 2; fi
              :
            done
          done
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    }
    inner "$@" || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
exit "$?"
