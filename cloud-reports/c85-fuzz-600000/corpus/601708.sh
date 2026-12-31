x=a
set -o pipefail
{
  case "$x" in
    a|b?)
      {
        printf '%s\n' "69:$x:$1:$#"
        (exit 5)
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
