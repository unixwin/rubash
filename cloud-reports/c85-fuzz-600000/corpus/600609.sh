x=ax
set -T
trap 'echo "RETURN:$?:$x"' RETURN
{
  (
    set -m
    (
      case "$x" in
        [ab]*)
          [[ $x = a* ]] && {
            v=$(
              printf '<%s>\n' "85:$x" >&2
              [[ $x = a* ]]
            )
            echo "sub:$?:$v"
          } || echo "fallback:$?"
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait %1
    echo "wait:$?"
  )
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - RETURN
echo "end:$?:$x"
