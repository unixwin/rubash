x=a
set -o pipefail
{
  (
    (
      case "$x$1" in
        a|b?)
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          (( n+=1 ))
          printf '<%s>\n' "72:$x:$1:$#"
          false
          trap - RETURN
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
