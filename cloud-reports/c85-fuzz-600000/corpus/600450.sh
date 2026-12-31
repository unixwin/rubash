x=ab
(
  set -m
  (
    case "$x$i" in
      [ab]*)
        ! false && {
          set -o pipefail
          {
            trap 'echo "ERR:$?:$x"' ERR
            {
              read -r v
              printf '<%s>\n' "85:$x" >&2
              echo "err:$x" >&2
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            trap - ERR
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  ) &
  wait -f "$!"
  echo "wait:$?"
)
