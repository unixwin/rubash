x=a
i=0
until (( i >= 3 )); do
  (( ++i ))
  echo "iter:$?:$i"
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  (
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -o pipefail
          {
            case "$x" in
              [ab]*)
                x+=z
                printf '<%s>\n' "8:$x:$v" >&2
                (exit 0)
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return "$?"
        }
        inner b
        echo "fn:$?:$x"
      }
      outer ab "$x"
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
  trap - DEBUG
  if (( i > 1 )); then continue; fi
done
exit "$?"
