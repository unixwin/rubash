x=a
(( $# == 0 )) && {
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  v=$(
    case "$x$1" in
      [ab]*)
        (( n+=1 ))
        printf '%s\0' "79:$x:$i:$j"
        (( n % 2 ))
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
  trap - RETURN
} || echo "fallback:$?"
exit "$?"
