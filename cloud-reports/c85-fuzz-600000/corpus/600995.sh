x=b
i=0
while (( i < 2 )); do
  (( ++i ))
  if [[ $x = b* ]]; then continue; fi
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        set -m
        (
          if (( $# == 0 )); then
            {
              printf '%s\0' "37:$x"
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          else
            echo "no:$x"
          fi
        ) &
        wait %1
        echo "wait:$?"
      )
      return "$?"
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer ab "$x"
  x+=a
done
