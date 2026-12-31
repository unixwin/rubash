x=ax
trap 'echo "EXIT:$?:$x" >&2' EXIT
(
  set -m
  (
    case "$x" in
      a|b?)
        set -o pipefail
        {
          for ((i=1;i<=3;i++)); do
            if (( i > 1 )); then break; fi
            printf '%s\0' "95:$x" >&2
            :
            x+=a
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  ) &
  wait -f %+
  echo "wait:$?"
)
echo "end:$?:$x"
