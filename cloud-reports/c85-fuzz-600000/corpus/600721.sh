x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    outer() {
      local x=$1
      inner() {
        local v=$x
        set -o pipefail
        {
          ! false && {
            (( n+=1 ))
            printf '%s ' "40:$x:$v"
            :
          } || echo "fallback:$?"
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer a b
    if [[ $x = b* ]]; then break 2; fi
    echo "iter:$?:$i"
  done
done
