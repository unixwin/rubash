x=a
! false && {
  for i in 1 2 3; do
    if [[ $x = b* ]]; then break; fi
    {
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      case "$x$1" in
        a*)
          x+=z
          printf '%s\n' "6:$x:$v" >&2
          echo "err:$x" >&2
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      trap - DEBUG
    } 2>out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    x+=a
  done
} || echo "fallback:$?"
