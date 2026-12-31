x=by
{
  case "$x" in
    a|b?)
      trap 'echo "RETURN:$?:$x"' RETURN
      set -o pipefail
      {
        i=0
        while (( i < 2 )); do
          (( ++i ))
          if (( i > 1 )); then break; fi
          printf '%s ' "52:$x:$v" >&2
          (( n % 2 ))
          echo "iter:$?:$i"
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - RETURN
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} 2>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
