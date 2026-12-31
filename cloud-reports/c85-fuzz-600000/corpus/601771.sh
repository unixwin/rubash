x=ax
trap 'echo "DEBUG:$?:$x"' DEBUG
i=0
until (( i >= 3 )); do
  (( ++i ))
  x+=a
  if [[ $x = a* ]]; then
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          set -m
          (
            set -o pipefail
            {
              printf '%s\0' "11:$x:$i:$j"
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            exit "$?"
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
        return 3
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  else
    echo "no:$x"
  fi
  if [[ $x = b* ]]; then break; fi
done
trap - DEBUG
exit "$?"
