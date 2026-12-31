x=by
(( $# == 0 )) && {
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  {
    read -r v
    case "$x" in
      a*)
        v=$(
          printf '<%s>\n' "26:$?:$x"
          false
        )
        echo "sub:$?:$v"
      ;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
  trap - DEBUG
} || echo "fallback:$?"
