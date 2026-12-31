x=a
(
  (
    v=$(
      set -E
      trap 'echo "ERR:$?:$x" >&2' ERR
      if [[ -n $x ]]; then
        outer() {
          local x=$1
          inner() {
            local x=$1
            case "$x" in
              [ab]*)
                printf '%s\0' "76:$?:$x" >&2
                :
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer bx
      else
        echo "no:$x"
      fi
      trap - ERR
    )
    echo "sub:$?:$v"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
