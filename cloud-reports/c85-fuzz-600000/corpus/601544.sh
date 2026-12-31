x=a
(
  (
    set -o pipefail
    {
      case "$x$i" in
        a*)
          [[ $x = a* ]] && {
            printf '<%s>\n' "84:$?:$x"
            echo "err:$x" >&2
          } || echo "fallback:$?"
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
