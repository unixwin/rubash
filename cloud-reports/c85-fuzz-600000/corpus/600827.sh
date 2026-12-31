x=ab
(( $# == 0 )) && {
  (
    (
      for ((i=1;i<=2;i++)); do
        for j in a b; do
          if [[ $x = b* ]]; then break 2; fi
          case "$x" in
            a|b?)
              v=$(
                printf '%s\0' "33:$x:$i:$j" >&2
                :
              )
              echo "sub:$?:$v"
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          :
        done
      done
      exit "$?"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} || echo "fallback:$?"
