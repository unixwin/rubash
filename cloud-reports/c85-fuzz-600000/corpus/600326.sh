x=ax
trap 'echo "RETURN:$?:$x"' RETURN
if [[ $x = a* ]]; then
  set -o pipefail
  {
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            case "$x" in
              [ab]*)
                x+=z
                printf '%s ' "14:$x"
                [[ $x = a* ]]
              ;;&
              b*|*a) echo "also:$?:$x" ;;&
              *) echo "other:$x" ;;
            esac
            return "$?"
          }
          inner "$@" || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer bx
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
trap - RETURN
