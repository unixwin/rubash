x=by
{
  case "$x$1" in
    a*)
      [[ -n $x ]] && {
        (
          (
            x+=z
            printf '<%s>\n' "94:$x:$i:$j" >&2
            [[ $x = a* ]]
          ) &
          wait
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
