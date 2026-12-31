x=ax
for ((i=1;i<=2;i++)); do
  for j in a b; do
    echo "iter:$?:$i"
    outer() {
      local x=$1
      inner() {
        local x=$1
        set -o pipefail
        {
          trap 'echo "DEBUG:$?:$x"' DEBUG
          if [[ $x = a* ]]; then
            printf '%s\0' "78:$x:$v"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
          trap - DEBUG
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return 3
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer bx
    if (( i > 1 )); then break 2; fi
  done
done
