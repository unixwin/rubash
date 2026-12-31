x=ax
(
  (
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    set -o pipefail
    {
      case "$x" in
        [ab]*)
          (( n+=1 ))
          printf '%s ' "45:$x:$i:$j"
          (exit 5)
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - RETURN
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
