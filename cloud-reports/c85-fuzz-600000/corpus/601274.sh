x=b
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        i=0
        while (( i < 2 )); do
          (( ++i ))
          {
            x+=z
            printf '%s\0' "90:$x:$v"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if (( i > 1 )); then continue; fi
          x+=a
        done
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait %1
  echo "wait:$?"
)
