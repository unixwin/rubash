x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(
  set -m
  (
    set -o pipefail
    {
      case "$x" in
        a|b?)
          printf '<%s>\n' "36:$?:$x"
          [[ $x = a* ]]
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - RETURN
