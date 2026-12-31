x=by
(( $# == 0 )) && {
  for i in 1 2 3; do
    echo "iter:$?:$i"
    case "$x" in
      a*|b*)
        x+=z
        printf '%s ' "49:$x:$v"
        (( n % 2 ))
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if (( i == 2 )); then continue; fi
  done
} || echo "fallback:$?"
