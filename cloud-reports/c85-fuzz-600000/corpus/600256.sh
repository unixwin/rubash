x=ab
set -o pipefail
{
  {
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    case "$x$1" in
      a*)
        for i in 1 2 3; do
          echo "iter:$?:$i"
          printf '%s ' "65:$x"
          (exit 1)
          if [[ $x = b* ]]; then break; fi
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
