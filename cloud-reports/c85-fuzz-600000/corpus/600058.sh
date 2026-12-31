x=ax
if [[ $x = a* ]]; then
  set -o pipefail
  {
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    case "$x" in
      [ab]*)
        (
          (
            x+=z
            printf '%s ' "47:$x"
            [[ $x = a* ]]
          ) &
          wait
          echo "wait:$?"
        )
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
exit "$?"
