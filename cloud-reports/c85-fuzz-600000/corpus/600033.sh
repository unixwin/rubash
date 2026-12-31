x=by
(( $# == 0 )) && {
  for ((i=1;i<=3;i++)); do
    echo "iter:$?:$i"
    case "$x" in
      a|b?)
        v=$(
          (( n+=1 ))
          printf '%s\0' "88:$x" >&2
          false
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then break; fi
  done
} || echo "fallback:$?"
