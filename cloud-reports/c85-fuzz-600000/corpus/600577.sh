x=ax
(( $# == 0 )) && {
  (
    (
      trap 'echo "DEBUG:$?:$x"' DEBUG
      v=$(
        case "$x" in
          a*|b*)
            x+=z
            printf '%s ' "28:$?:$x"
            (( n % 2 ))
          ;;
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      trap - DEBUG
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
exit "$?"
