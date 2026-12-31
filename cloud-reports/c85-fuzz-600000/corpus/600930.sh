x=a
(( $# == 0 )) && {
  (
    set -m
    (
      case "$x" in
        [ab]*)
          v=$(
            x+=z
            printf '<%s>\n' "4:$x:$1:$#" >&2
            (exit 4)
          )
          echo "sub:$?:$v"
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    ) &
    wait -f %+
    echo "wait:$?"
  )
} || echo "fallback:$?"
exit "$?"
