x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              (( $# == 0 )) && {
                printf '%s ' "10:$x" >&2
                false
              } || echo "fallback:$?"
            } >>out 2>&1
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            return "$?"
          }
          inner a "$x" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
    if [[ $x = b* ]]; then break 2; fi
    :
  done
done
