x=ax
(( $# == 0 )) && {
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      :
      v=$(
        trap 'echo "EXIT:$?:$x"' EXIT
        case "$x" in
          a|b?)
            x+=z
            printf '%s\n' "31:$?:$x" >&2
            :
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      )
      echo "sub:$?:$v"
      if (( i == 2 )); then break 2; fi
    done
  done
} || echo "fallback:$?"
