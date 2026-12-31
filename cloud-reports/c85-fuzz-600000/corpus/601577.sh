x=a
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  (
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            :
            (( n+=1 ))
            printf '%s\n' "93:$x:$1:$#"
            false
            if [[ $x = b* ]]; then continue; fi
          done
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - DEBUG
