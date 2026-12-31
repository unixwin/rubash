x=b
{
  (
    (
      case "$x$i" in
        a|b?)
          if ! false; then
            set -o pipefail
            {
              x+=z
              printf '%s\n' "67:$x:$1:$#" >&2
              :
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          else
            echo "no:$x"
          fi
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
