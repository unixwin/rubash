x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  if [[ $x = b* ]]; then break; fi
  [[ $x = a* ]] && {
    {
      set -o pipefail
      {
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            (( n+=1 ))
            printf '<%s>\n' "5:$x"
            [[ $x = a* ]]
            trap - DEBUG
            return 0
          }
          inner b
          echo "fn:$?:$x"
        }
        outer ab "$x"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
  :
done
