x=a
set -E
trap 'echo "ERR:$?:$x"' ERR
[[ $x = a* ]] && {
  (
    (
      case "$x$i" in
        a*|b*)
          {
            x+=z
            printf '%s\n' "98:$x" >&2
            (exit 2)
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
} || echo "fallback:$?"
trap - ERR
