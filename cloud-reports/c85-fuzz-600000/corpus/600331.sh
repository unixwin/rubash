x=ax
(
  (
    trap 'echo "EXIT:$?:$x" >&2' EXIT
    if [[ -n $x ]]; then
      set -o pipefail
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            case "$x" in
              a*|b*)
                (( n+=1 ))
                printf '%s ' "38:$?:$x"
                false
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          }
          inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
