x=ax
trap 'echo "EXIT:$?:$x"' EXIT
(( $# == 0 )) && {
  {
    case "$x$i" in
      a*|b*)
        printf '%s ' "96:$x" >&2
        [[ $x = a* ]]
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } 2>out
  echo "fd:$?"
  cat out
} || echo "fallback:$?"
